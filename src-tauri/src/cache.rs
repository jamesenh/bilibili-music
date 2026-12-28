//! 管理本地音频缓存：按 `(bvid, cid, quality_id, codec)` 隔离文件、并发单飞、
//! 命中和下载时校验音频结构，失败或取消时自动清理 `.part` 临时文件。
//!
//! 沿用既有缓存键的SHA-1输入格式，使同一设备上的本地音频文件
//! 可以直接复用且绝不会在多P合集或不同编码间串歌。

mod validation;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use futures_util::StreamExt;
use tokio::fs::{self, File};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

#[cfg(test)]
pub(crate) use self::validation::audio_sample;
pub(crate) use self::validation::open_audio;
use crate::client::BiliClient;
use crate::models::{cache_file_name, is_plain_file_name, KNOWN_QUALITIES};

/// 进程内唯一临时文件序号，防止并发或异常残留导致临时文件名冲突。
static PART_SEQ: AtomicU64 = AtomicU64::new(1);

/// 临时 `.part` 文件的RAII清理守卫。
///
/// 无论是流式下载报错还是上层取消切歌导致Future被drop，只要未调用 `disarm`，
/// 离开作用域时都会自动清理半截 `.part` 文件。
struct TempPartGuard {
    path: PathBuf,
    armed: bool,
}

impl TempPartGuard {
    /// 创建一个已武装的临时文件守卫。
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    /// 在文件原子落盘成功后解除自动删除。
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempPartGuard {
    /// 未解除时同步删除临时文件，保证异常或取消不留垃圾。
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// 音频缓存管理器，维护根目录与按文件名粒度的并发下载互斥锁。
#[derive(Clone)]
pub struct AudioCache {
    cache_dir: PathBuf,
    in_flight: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl AudioCache {
    /// 定位并创建平台默认音频缓存目录（Windows与Python版同为 `%LOCALAPPDATA%\BiliMusic\Cache`）。
    ///
    /// # Errors
    /// 系统缓存目录不可用或创建目录失败时返回错误。
    pub fn new() -> Result<Self> {
        let base_dir = dirs::cache_dir()
            .or_else(dirs::data_local_dir)
            .ok_or_else(|| anyhow!("无法获取系统本地缓存目录"))?;

        #[cfg(target_os = "windows")]
        let cache_dir = base_dir.join("BiliMusic").join("Cache");
        #[cfg(not(target_os = "windows"))]
        let cache_dir = base_dir.join("BiliMusic");

        Self::with_dir(cache_dir)
    }

    /// 使用指定目录构造音频缓存（供测试注入沙箱目录，不触碰真实缓存）。
    ///
    /// # Errors
    /// 无法创建目标目录时返回错误。
    pub fn with_dir(cache_dir: PathBuf) -> Result<Self> {
        if !cache_dir.exists() {
            std::fs::create_dir_all(&cache_dir)?;
        }
        Ok(Self {
            cache_dir,
            in_flight: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// 返回缓存根目录，用于向Tauri资产协议动态授权或对外展示。
    pub fn get_cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// 按 `(bvid, cid, quality_id, codec)` 计算标准缓存文件名。
    pub fn file_name_for(&self, bvid: &str, cid: i64, quality_id: i32, codec: &str) -> String {
        cache_file_name(bvid, cid, quality_id, codec)
    }

    /// 按 `(bvid, cid, quality_id, codec)` 计算完整缓存文件路径。
    pub fn path_for(&self, bvid: &str, cid: i64, quality_id: i32, codec: &str) -> PathBuf {
        self.cache_dir
            .join(self.file_name_for(bvid, cid, quality_id, codec))
    }

    /// 按原缓存键查找有效音频，旧版可读文件名也必须通过路径与内容校验。
    pub fn lookup(&self, bvid: &str, cid: i64, quality_id: i32, codec: &str) -> Option<PathBuf> {
        self.resolve_existing_file(&self.file_name_for(bvid, cid, quality_id, codec))
            .or_else(|| self.resolve_existing_file(&format!("{bvid}_{cid}_{quality_id}.m4a")))
    }

    /// 按常见档位盲查本地缓存：指定档位优先试对应档位，未指定则从高到低试三档常规音质。
    pub fn blind_lookup(
        &self,
        bvid: &str,
        cid: i64,
        preferred_quality: Option<i32>,
    ) -> Option<(i32, String, PathBuf)> {
        if let Some(qid) = preferred_quality {
            // 常规三档编码为 mp4a.40.2，先盲查该组合与空codec旧键
            for codec in ["mp4a.40.2", ""] {
                if let Some(path) = self.lookup(bvid, cid, qid, codec) {
                    return Some((qid, codec.to_string(), path));
                }
            }
            return None;
        }

        for &(qid, codec) in KNOWN_QUALITIES {
            if let Some(path) = self.lookup(bvid, cid, qid, codec) {
                return Some((qid, codec.to_string(), path));
            }
        }
        None
    }

    /// 仅返回缓存目录内通过音频结构校验的普通文件，杜绝从旧索引或旧文件名绕过校验。
    pub fn resolve_existing_file(&self, file_name: &str) -> Option<PathBuf> {
        if !is_plain_file_name(file_name) {
            return None;
        }
        let path = self.cache_dir.join(file_name);
        open_audio(&path)?;
        Some(path)
    }

    /// 取得单个缓存键对应的异步锁，避免并发下载同一首曲目互相踩踏 `.part` 或目标文件。
    async fn lock_for_key(&self, file_name: &str) -> Arc<Mutex<()>> {
        let mut map = self.in_flight.lock().await;
        map.entry(file_name.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// 流式下载音频并原子写入本地缓存，支持主地址与备用CDN地址依次回退。
    ///
    /// # Errors
    /// 所有候选地址均下载失败、内容无效或本地写入/重命名失败时返回错误，
    /// 失败与取消时均确保清理 `.part` 临时文件。
    pub async fn download_and_cache(
        &self,
        client: &BiliClient,
        urls: &[String],
        bvid: &str,
        cid: i64,
        quality_id: i32,
        codec: &str,
    ) -> Result<PathBuf> {
        if urls.is_empty() {
            return Err(anyhow!("未提供可用的音频下载地址"));
        }

        let file_name = self.file_name_for(bvid, cid, quality_id, codec);
        let final_path = self.cache_dir.join(&file_name);

        // 旧版可能将 302 网页保存为非空的 .m4a。仅在新文件校验成功后替换，避免误删并发下载的成品。
        if valid_audio(&final_path).await? {
            return Ok(final_path);
        }

        // 同键单飞锁：第二个并发下载者会在此等待，拿到锁后再次检查即可直接复用成品
        let key_lock = self.lock_for_key(&file_name).await;
        let _guard = key_lock.lock().await;

        if valid_audio(&final_path).await? {
            return Ok(final_path);
        }

        fs::create_dir_all(&self.cache_dir).await?;

        let mut last_err: Option<anyhow::Error> = None;
        for url in urls {
            if url.trim().is_empty() {
                continue;
            }
            match self.download_single_url(client, url, &final_path).await {
                Ok(()) => return Ok(final_path),
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow!("所有音频下载地址均失败")))
    }

    /// 从单个 CDN 地址流式写入临时文件，确认整首音频有效后才替换成品。失败交由外层尝试备用地址。
    async fn download_single_url(
        &self,
        client: &BiliClient,
        url: &str,
        final_path: &Path,
    ) -> Result<()> {
        let resp = client.open_media_stream(url).await?;
        // 缓存请求不带 Range，不能将返回的局部音频当作整首。播放本地文件时的 Range 请求不受影响。
        if resp.status() != reqwest::StatusCode::OK
            || resp.headers().contains_key(reqwest::header::CONTENT_RANGE)
        {
            return Err(anyhow!("音频服务器未返回完整文件"));
        }
        let expected = resp.content_length();

        let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
        let base_name = final_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("audio.m4a");
        let part_path = final_path.with_file_name(format!("{base_name}.{seq}.part"));
        let mut part_guard = TempPartGuard::new(part_path.clone());

        let mut file = File::create(&part_path).await?;
        let mut stream = resp.bytes_stream();
        let mut bytes_written: u64 = 0;

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|e| anyhow!("流式下载中断: {}", e.without_url()))?;
            if !chunk.is_empty() {
                file.write_all(&chunk).await?;
                bytes_written += chunk.len() as u64;
            }
        }

        file.flush().await?;
        file.sync_all().await?;
        drop(file);

        // CDN签名过期时偶发200空响应，落盘0字节会导致后续永久播不出声
        if bytes_written == 0 {
            return Err(anyhow!("下载得到 0 字节，音源可能已失效"));
        }
        // CDN 也可能以 200 或通用二进制类型返回网页。按实际落盘内容核验，错误中不携带响应正文和地址。
        if expected.is_some_and(|size| size != bytes_written) || !valid_audio(&part_path).await? {
            return Err(anyhow!("下载的音频格式无效或文件不完整，请稍后重试"));
        }

        replace_file_async(&part_path, final_path).await?;
        part_guard.disarm();
        Ok(())
    }

    /// 删除单条已缓存音频文件（仅接受纯文件名，防止路径穿越）。
    ///
    /// # Errors
    /// 文件名非法，或文件被播放器占用/权限不足无法删除时返回错误。
    pub fn remove_file(&self, file_name: &str) -> Result<bool> {
        if !is_plain_file_name(file_name) {
            return Err(anyhow!("非法的缓存文件名"));
        }
        let path = self.cache_dir.join(file_name);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(anyhow!("无法删除缓存文件（可能正在播放）: {e}")),
        }
    }

    /// 刷新列表时只按磁盘上的非空文件对账，保留旧版错误页对应的曲目入口。
    /// 点播或缓存合集时才核验音频并按需重新下载，避免启动时遍历所有分段或批量请求网络。
    pub fn list_audio_file_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.cache_dir) else {
            return names;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("m4a")
                && entry
                    .metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
            {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    names.push(name.to_string());
                }
            }
        }
        names
    }

    /// 清空缓存目录中可删除的 `.m4a` 与残留 `.part` 文件，返回成功删除的音频数。
    pub fn clear_all(&self) -> usize {
        let mut removed = 0usize;
        let Ok(entries) = std::fs::read_dir(&self.cache_dir) else {
            return 0;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str());
            if ext == Some("m4a") {
                if std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            } else if ext == Some("part") {
                let _ = std::fs::remove_file(&path);
            }
        }
        removed
    }
}

/// 结构校验需要跨多个媒体分段寻址，整次检查放在阻塞线程池，避免每次读取都切换任务。
async fn valid_audio(path: &Path) -> Result<bool> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || open_audio(&path).is_some())
        .await
        .map_err(|_| anyhow!("音频校验任务中断"))
}

/// 异步原子替换目标文件，兼容Windows上目标已存在的情况。
async fn replace_file_async(src: &Path, dst: &Path) -> std::io::Result<()> {
    match fs::rename(src, dst).await {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            if dst.exists() {
                fs::remove_file(dst).await?;
            }
            fs::rename(src, dst).await
        }
        Err(err) => Err(err),
    }
}

/// 为回环下载测试构造具有真实容器结构的二进制响应，避免用任意文本冒充有效音频。
#[cfg(test)]
pub(crate) fn audio_response(payload: &[u8]) -> Vec<u8> {
    let body = audio_sample(payload);
    let header = format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: audio/mp4\r\nContent-Length: {}\r\n\r\n", body.len());
    [header.as_bytes(), &body].concat()
}

#[cfg(test)]
mod tests {
    //! 使用沙箱目录与本地回环HTTP服务验证并发单飞、零字节拒绝、备用地址回退与清理。

    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::{audio_response, audio_sample, AudioCache};
    use crate::client::{BiliClient, ClientConfig};
    use crate::session::SessionStore;

    /// 创建测试专用沙箱根目录。
    fn sandbox_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "bilimusic_cache_test_{label}_{}_{nanos}",
            std::process::id()
        ))
    }

    /// 构造指向本地沙箱且无延迟的测试客户端。
    fn test_client(root: &Path) -> BiliClient {
        BiliClient::with_store_and_config(
            SessionStore::with_path(root.join("session.json")),
            ClientConfig {
                min_request_interval: Duration::from_millis(0),
                max_retries: 1,
                base_backoff: Duration::from_millis(1),
                timeout: Duration::from_secs(5),
                warmup_url: "http://127.0.0.1:1/unused".into(),
            },
        )
        .unwrap()
    }

    /// 并发下载同一首曲目必须串行单飞，只发起一次HTTP请求且文件完整。
    #[tokio::test]
    async fn deduplicates_concurrent_downloads_for_same_key() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await.unwrap();
            hits_srv.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(40)).await;
            // 80 字节的容器头加媒体正文，仍须完整落盘 2048 字节。
            socket
                .write_all(&audio_response(&[0xAB; 1968]))
                .await
                .unwrap();
            socket.shutdown().await.unwrap();
        });

        let root = sandbox_dir("concurrent");
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let client = test_client(&root);
        let urls = vec![format!("http://{addr}/track.m4s")];

        let (r1, r2) = tokio::join!(
            cache.download_and_cache(&client, &urls, "BV1dup", 101, 30280, "mp4a.40.2"),
            cache.download_and_cache(&client, &urls, "BV1dup", 101, 30280, "mp4a.40.2"),
        );

        let p1 = r1.unwrap();
        let p2 = r2.unwrap();
        assert_eq!(p1, p2);
        assert_eq!(std::fs::metadata(&p1).unwrap().len(), 2048);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 收到0字节响应时必须报错、不落盘且不留.part临时文件。
    #[tokio::test]
    async fn rejects_zero_byte_response_and_cleans_part() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            socket.shutdown().await.unwrap();
        });

        let root = sandbox_dir("zero");
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let client = test_client(&root);
        let urls = vec![format!("http://{addr}/empty.m4s")];

        let err = cache
            .download_and_cache(&client, &urls, "BV1zero", 202, 30280, "mp4a.40.2")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("0 字节"));
        assert!(cache.lookup("BV1zero", 202, 30280, "mp4a.40.2").is_none());
        assert!(cache.list_audio_file_names().is_empty());

        // 确认目录下无残留 .part
        let leftover_parts: Vec<_> = std::fs::read_dir(cache.get_cache_dir())
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("part"))
            .collect();
        assert!(leftover_parts.is_empty());

        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 主备地址都没有给出完整音频时应报错，不能把半首音频或错误页改名为正式文件。
    #[tokio::test]
    async fn rejects_partial_and_invalid_downloads_without_publishing() {
        let root = sandbox_dir("invalid");
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let partial = audio_sample(b"partial");
            let mut cut = audio_sample(b"truncated");
            cut.pop();
            for (status, body) in [
                ("206 Partial Content", partial.as_slice()),
                ("200 OK", cut.as_slice()),
                ("200 OK", br#"{"code":-1}"#),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 1024];
                let _ = socket.read(&mut buf).await.unwrap();
                let header = format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: audio/mp4\r\nContent-Length: {}\r\n\r\n", body.len());
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(body).await.unwrap();
            }
        });
        let urls = ["partial", "truncated", "json"].map(|name| format!("{base}/{name}"));
        let err = cache
            .download_and_cache(
                &test_client(&root),
                &urls,
                "BVinvalid",
                1,
                30280,
                "mp4a.40.2",
            )
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "下载的音频格式无效或文件不完整，请稍后重试"
        );
        server.await.unwrap();
        assert_eq!(std::fs::read_dir(cache.get_cache_dir()).unwrap().count(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 旧文件名与空编码的摘要都不能绕过校验，原有的正常旧文件仍可离线播放。
    #[test]
    fn validates_legacy_names_and_empty_codec_keys() {
        let root = sandbox_dir("legacy");
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let legacy = cache.get_cache_dir().join("BVlegacy_10_30280.m4a");
        let empty_codec = cache.path_for("BVlegacy", 10, 30280, "");
        for path in [&legacy, &empty_codec] {
            std::fs::write(path, b"<html>302 Found</html>").unwrap();
        }
        assert!(cache.blind_lookup("BVlegacy", 10, Some(30280)).is_none());
        std::fs::write(&legacy, audio_sample(b"legacy")).unwrap();
        assert_eq!(
            cache.lookup("BVlegacy", 10, 30280, "mp4a.40.2"),
            Some(legacy)
        );
        std::fs::write(root.join("escape_10_30280.m4a"), audio_sample(b"outside")).unwrap();
        assert!(cache.lookup("../escape", 10, 30280, "mp4a.40.2").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 主地址返回403时必须自动尝试备用地址并成功落盘，同时验证盲查按高到低命中。
    #[tokio::test]
    async fn falls_back_to_backup_url_and_blind_lookup_prefers_highest() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let n = socket.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("GET /primary ") {
                    socket
                        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                        .await
                        .unwrap();
                } else {
                    socket.write_all(&audio_response(b"M4AD")).await.unwrap();
                }
                socket.shutdown().await.unwrap();
            }
        });

        let root = sandbox_dir("backup");
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let client = test_client(&root);
        let urls = vec![
            format!("http://{addr}/primary"),
            format!("http://{addr}/backup"),
        ];

        let saved = cache
            .download_and_cache(&client, &urls, "BV1bak", 303, 30232, "mp4a.40.2")
            .await
            .unwrap();
        assert!(saved.exists());
        assert_eq!(std::fs::read(&saved).unwrap(), audio_sample(b"M4AD"));

        // 再放一个更高音质 30280 的文件，验证自动盲查优先命中高音质且不同codec隔离
        let high_path = cache.path_for("BV1bak", 303, 30280, "mp4a.40.2");
        std::fs::write(&high_path, audio_sample(b"HIGH")).unwrap();
        let (qid, codec, hit_path) = cache.blind_lookup("BV1bak", 303, None).unwrap();
        assert_eq!(qid, 30280);
        assert_eq!(codec, "mp4a.40.2");
        assert_eq!(hit_path, high_path);

        // 删除非法路径穿越必须报错
        assert!(cache.remove_file("../escape.m4a").is_err());

        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
