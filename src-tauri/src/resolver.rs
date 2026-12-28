//! 音频解析与缓存编排状态机，不依赖Tauri运行时，支持独立集成测试。
//!
//! 核心流程：补齐分P详情 -> 查索引/盲查本地缓存 -> 请求playurl -> 选音质
//! -> 流式原子下载（含备用CDN回退）-> 写入缓存索引。
//!
//! 切歌并发安全：每次新的播放解析都会递增世代号并向旧任务发送取消信号，
//! 旧任务被立即中断并通过RAII清理 `.part` 文件，绝不把过时结果返回给前端。

use anyhow::{anyhow, Result};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{watch, Mutex};

use crate::api::BiliApi;
use crate::cache::AudioCache;
use crate::client::BiliClient;
use crate::db::LibraryDb;
use crate::models::{quality_fallback_bps, CachedTrackItem, Page, ResolvedAudio, Video};
use crate::parser::pick_audio_track;

/// 管理音频解析与后台合集缓存的状态机。
#[derive(Clone)]
pub struct AudioResolver {
    client: BiliClient,
    api: BiliApi,
    cache: AudioCache,
    db: LibraryDb,
    /// 当前活跃播放解析的世代号，切歌时单调递增。
    generation: Arc<AtomicU64>,
    /// 向正在执行中的旧播放解析发送取消信号。
    active_cancel: Arc<Mutex<Option<watch::Sender<bool>>>>,
}

/// 取得当前Unix毫秒时间戳，系统时钟异常时返回0。
fn chrono_now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl AudioResolver {
    /// 注入网络、接口、缓存与数据库依赖构造解析器。
    pub fn new(client: BiliClient, api: BiliApi, cache: AudioCache, db: LibraryDb) -> Self {
        Self {
            client,
            api,
            cache,
            db,
            generation: Arc::new(AtomicU64::new(0)),
            active_cancel: Arc::new(Mutex::new(None)),
        }
    }

    /// 主动取消当前正在进行的播放解析任务，并递增世代号隔离滞后回调。
    pub async fn cancel_active(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let mut slot = self.active_cancel.lock().await;
        if let Some(tx) = slot.take() {
            let _ = tx.send(true);
        }
    }

    /// 抢占新的播放世代并注册本轮取消通道，同时中断上一首未完成的解析。
    async fn begin_playback_generation(&self) -> (u64, watch::Receiver<bool>) {
        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = watch::channel(false);
        let mut slot = self.active_cancel.lock().await;
        if let Some(prev_tx) = slot.replace(tx) {
            let _ = prev_tx.send(true);
        }
        (my_gen, rx)
    }

    /// 检查给定世代号是否仍是当前有效播放任务。
    fn is_current(&self, gen: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == gen
    }

    /// 解析并缓存指定分P用于立即播放；若中途被新切歌取消则返回 `Ok(None)`。
    ///
    /// # Errors
    /// 分P越界、网络/接口失败、无可用音轨或本地缓存写入失败时返回错误。
    pub async fn resolve_for_playback(
        &self,
        video: Video,
        page_index: usize,
        preferred_quality: Option<i32>,
    ) -> Result<Option<ResolvedAudio>> {
        let (my_gen, mut cancel_rx) = self.begin_playback_generation().await;

        let res = self
            .resolve_inner(
                video,
                page_index,
                preferred_quality,
                Some((my_gen, &mut cancel_rx)),
            )
            .await;

        match res {
            Ok(Some(resolved)) if self.is_current(my_gen) => Ok(Some(resolved)),
            Ok(_) => Ok(None),
            Err(e) => {
                // 已被新任务取代时静默丢弃旧任务的错误，防止界面弹出上一首歌的报错
                if !self.is_current(my_gen) {
                    Ok(None)
                } else {
                    Err(e)
                }
            }
        }
    }

    /// 后台缓存单个分P，不取消当前正在进行的播放任务（用于一键缓存合集）。
    ///
    /// # Errors
    /// 分P越界、网络或磁盘写入失败时返回错误。
    pub async fn cache_page_background(
        &self,
        video: Video,
        page_index: usize,
        preferred_quality: Option<i32>,
    ) -> Result<ResolvedAudio> {
        self.resolve_inner(video, page_index, preferred_quality, None)
            .await?
            .ok_or_else(|| anyhow!("后台缓存任务意外中止"))
    }

    /// 补全详情后校验本地音频。缺失或损坏时重新获取该分 P 的音轨，通过下载校验后更新索引。
    async fn resolve_inner(
        &self,
        mut video: Video,
        page_index: usize,
        preferred_quality: Option<i32>,
        mut cancel_ctx: Option<(u64, &mut watch::Receiver<bool>)>,
    ) -> Result<Option<ResolvedAudio>> {
        // 1. 若缺少分P列表（例如直接点击搜索结果或收藏夹），先请求 view 补齐真实 cid 与分P时长
        if video.pages.is_empty() {
            let detailed = match &mut cancel_ctx {
                Some((gen, rx)) => {
                    if !self.is_current(*gen) {
                        return Ok(None);
                    }
                    tokio::select! {
                        biased;
                        _ = wait_cancelled(rx) => return Ok(None),
                        r = self.api.get_video_detail(&video.bvid) => r?,
                    }
                }
                None => self.api.get_video_detail(&video.bvid).await?,
            };
            video = detailed;
        }

        let page: Page = video
            .pages
            .get(page_index)
            .cloned()
            .ok_or_else(|| anyhow!("分P索引超出范围（共 {} 个分P）", video.pages.len()))?;

        if page.cid <= 0 {
            return Err(anyhow!("该分P缺少有效 cid，无法解析音频"));
        }

        if let Some(hit) = self.local_audio(&video, &page, preferred_quality).await {
            return Ok(Some(hit));
        }
        // 点播指定档位时仍允许在线升级；请求失败才退回同一cid的其他本地档位。
        let playback = cancel_ctx.is_some();
        let result = self
            .fetch_audio(&video, &page, preferred_quality, cancel_ctx)
            .await;
        if playback && result.is_err() && preferred_quality.is_some() {
            if let Some(hit) = self.local_audio(&video, &page, None).await {
                return Ok(Some(hit));
            }
        }
        result
    }

    /// 在阻塞线程池核验指定分 P 的本地文件。只复制查询键，避免后台逐首检查时重复复制整张合集。
    async fn check_local<T: Send + 'static>(
        &self,
        video: &Video,
        page: &Page,
        check: impl FnOnce(&AudioCache, &str, i64) -> Option<T> + Send + 'static,
    ) -> Option<T> {
        let cache = self.cache.clone();
        let bvid = video.bvid.clone();
        let cid = page.cid;
        tokio::task::spawn_blocking(move || check(&cache, &bvid, cid))
            .await
            .ok()?
    }

    /// 仅返回校验通过的缓存，让点播和合集续传都能将无效文件当作缺失的分 P 处理。
    pub(crate) async fn local_audio(
        &self,
        video: &Video,
        page: &Page,
        preferred_quality: Option<i32>,
    ) -> Option<ResolvedAudio> {
        // 2. 免请求快路径 A：查缓存索引（支持 Hi-Res/杜比等非常规档位精确命中）
        let db = self.db.clone();
        if let Some(indexed) = self
            .check_local(video, page, move |cache, bvid, cid| {
                db.find_cached_track(bvid, cid, preferred_quality, cache.get_cache_dir())
                    .ok()
                    .flatten()
            })
            .await
        {
            return Some(ResolvedAudio {
                local_path: indexed.file_path,
                bvid: video.bvid.clone(),
                cid: page.cid,
                quality_id: indexed.quality_id,
                codec: indexed.codec,
                bandwidth: if indexed.bandwidth > 0 {
                    indexed.bandwidth
                } else {
                    quality_fallback_bps(indexed.quality_id)
                },
                from_cache: true,
            });
        }

        // 3. 免请求快路径 B：索引缺失或已损坏时，按常见 (quality_id, codec) 组合盲查磁盘文件
        if let Some((qid, codec, hit_path)) = self
            .check_local(video, page, move |cache, bvid, cid| {
                cache.blind_lookup(bvid, cid, preferred_quality)
            })
            .await
        {
            let bw = quality_fallback_bps(qid);
            self.remember_index(video, page, qid, &codec, bw, &hit_path);
            return Some(ResolvedAudio {
                local_path: hit_path.to_string_lossy().to_string(),
                bvid: video.bvid.clone(),
                cid: page.cid,
                quality_id: qid,
                codec,
                bandwidth: bw,
                from_cache: true,
            });
        }

        None
    }

    /// 请求音轨并校验真实档位的缓存，必要时流式下载。已切歌返回空值，接口或落盘失败返回错误。
    async fn fetch_audio(
        &self,
        video: &Video,
        page: &Page,
        preferred_quality: Option<i32>,
        mut cancel_ctx: Option<(u64, &mut watch::Receiver<bool>)>,
    ) -> Result<Option<ResolvedAudio>> {
        // 4. 缓存未命中，请求 playurl 获取真实 DASH 音轨
        let tracks = match &mut cancel_ctx {
            Some((gen, rx)) => {
                if !self.is_current(*gen) {
                    return Ok(None);
                }
                tokio::select! {
                    biased;
                    _ = wait_cancelled(rx) => return Ok(None),
                    r = self.api.get_audio_tracks(&video.bvid, page.cid) => r?,
                }
            }
            None => self.api.get_audio_tracks(&video.bvid, page.cid).await?,
        };

        let track = pick_audio_track(&tracks, preferred_quality)
            .ok_or_else(|| anyhow!("该视频未提供有效音频流"))?
            .clone();

        // 5. 拿到真实 codec 后再查一次磁盘缓存（避免指定档位降级后的目标已在本地时重复下载）
        let codec = track.codecs.clone();
        if let Some(hit_path) = self
            .check_local(video, page, move |cache, bvid, cid| {
                cache.lookup(bvid, cid, track.id, &codec)
            })
            .await
        {
            self.remember_index(
                video,
                page,
                track.id,
                &track.codecs,
                track.bandwidth,
                &hit_path,
            );
            return Ok(Some(ResolvedAudio {
                local_path: hit_path.to_string_lossy().to_string(),
                bvid: video.bvid.clone(),
                cid: page.cid,
                quality_id: track.id,
                codec: track.codecs,
                bandwidth: track.bandwidth,
                from_cache: true,
            }));
        }

        // 6. 构造主地址 + 备用地址列表，流式原子下载到本地缓存
        let mut urls = Vec::with_capacity(1 + track.backup_urls.len());
        urls.push(track.base_url.clone());
        urls.extend(track.backup_urls.iter().cloned());

        let local_path = match &mut cancel_ctx {
            Some((gen, rx)) => {
                if !self.is_current(*gen) {
                    return Ok(None);
                }
                tokio::select! {
                    biased;
                    _ = wait_cancelled(rx) => return Ok(None),
                    r = self.cache.download_and_cache(
                        &self.client,
                        &urls,
                        &video.bvid,
                        page.cid,
                        track.id,
                        &track.codecs,
                    ) => r?,
                }
            }
            None => {
                self.cache
                    .download_and_cache(
                        &self.client,
                        &urls,
                        &video.bvid,
                        page.cid,
                        track.id,
                        &track.codecs,
                    )
                    .await?
            }
        };

        // 7. 顺手写入缓存索引（索引写失败不该让已下载成功的播放失败）
        self.remember_index(
            video,
            page,
            track.id,
            &track.codecs,
            track.bandwidth,
            &local_path,
        );

        Ok(Some(ResolvedAudio {
            local_path: local_path.to_string_lossy().to_string(),
            bvid: video.bvid.clone(),
            cid: page.cid,
            quality_id: track.id,
            codec: track.codecs,
            bandwidth: track.bandwidth,
            from_cache: false,
        }))
    }

    /// 将已落盘的音频文件写入sqlite索引；索引只服务于列表展示与快路径，失败不阻断播放。
    fn remember_index(
        &self,
        video: &Video,
        page: &Page,
        quality_id: i32,
        codec: &str,
        bandwidth: i64,
        local_path: &Path,
    ) {
        let file_name = local_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if file_name.is_empty() {
            return;
        }
        let size = local_path.metadata().map(|m| m.len() as i64).unwrap_or(0);
        let _ = self.db.record_cache_index(&CachedTrackItem {
            file_name,
            bvid: video.bvid.clone(),
            cid: page.cid,
            page_index: page.page.max(1),
            title: video.title.clone(),
            part: page.part.clone(),
            artist: video.owner_name.clone(),
            cover: video.pic.clone(),
            duration: page.duration,
            quality_id,
            codec: codec.to_string(),
            bandwidth,
            size_bytes: size,
            cached_at: chrono_now_ms(),
            file_path: local_path.to_string_lossy().to_string(),
        });
    }
}

/// 等待取消通道变为 `true` 或发送端被丢弃。
async fn wait_cancelled(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    loop {
        if rx.changed().await.is_err() || *rx.borrow() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    //! 使用本地Mock服务与沙箱目录验证解析全流程、二次缓存命中与切歌取消隔离。

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::AudioResolver;
    use crate::api::BiliApi;
    use crate::cache::{audio_response, audio_sample, AudioCache};
    use crate::client::{BiliClient, ClientConfig};
    use crate::db::LibraryDb;
    use crate::models::{Page, Video};
    use crate::session::SessionStore;

    /// 创建测试专用沙箱根目录。
    fn sandbox_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "bilimusic_resolver_test_{label}_{}_{nanos}",
            std::process::id()
        ))
    }

    /// 首次点播应自动补详情、取playurl并落盘写索引，二次点播必须零网络请求秒命中缓存。
    #[tokio::test]
    async fn resolves_downloads_and_reuses_cache_without_network() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let playurl_hits = Arc::new(AtomicUsize::new(0));
        let ph = playurl_hits.clone();

        let server = tokio::spawn(async move {
            // 预期请求：1次warmup + 1次view + 1次playurl + 1次audio下载 = 4次
            for _ in 0..4 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");

                let body = if first_line.starts_with("GET /warmup ") {
                    "ok".to_string()
                } else if first_line.contains("/x/web-interface/view") {
                    serde_json::json!({
                        "code": 0,
                        "data": {
                            "bvid": "BV1flow",
                            "aid": 1,
                            "title": "测试合集",
                            "pic": "//i0.hdslb.com/p.jpg",
                            "duration": 300,
                            "owner": { "name": "乐手", "mid": 7 },
                            "pages": [
                                { "cid": 111, "page": 1, "part": "第一首", "duration": 120 },
                                { "cid": 222, "page": 2, "part": "第二首", "duration": 180 }
                            ]
                        }
                    })
                    .to_string()
                } else if first_line.contains("/x/player/playurl") {
                    ph.fetch_add(1, Ordering::SeqCst);
                    serde_json::json!({
                        "code": 0,
                        "data": {
                            "dash": {
                                "audio": [
                                    {
                                        "id": 30280,
                                        "bandwidth": 192000,
                                        "codecs": "mp4a.40.2",
                                        "baseUrl": format!("http://{addr}/cdn/222.m4s")
                                    }
                                ]
                            }
                        }
                    })
                    .to_string()
                } else if first_line.starts_with("GET /cdn/222.m4s ") {
                    socket
                        .write_all(&audio_response(b"FAKE_M4A_STREAM_CONTENT"))
                        .await
                        .unwrap();
                    socket.shutdown().await.unwrap();
                    continue;
                } else {
                    "{}".to_string()
                };

                let resp = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(resp.as_bytes()).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });

        let root = sandbox_dir("flow");
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(root.join("session.json")),
            ClientConfig {
                min_request_interval: Duration::from_millis(0),
                max_retries: 1,
                base_backoff: Duration::from_millis(1),
                timeout: Duration::from_secs(5),
                warmup_url: format!("http://{addr}/warmup"),
            },
        )
        .unwrap();
        let api = BiliApi::with_base_url(client.clone(), format!("http://{addr}"));
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let db = LibraryDb::open_at(root.join("library.db")).unwrap();
        let resolver = AudioResolver::new(client, api, cache.clone(), db.clone());

        // 传入搜索态（pages 为空）的 Video，点播第 2P（index=1）
        let search_video = Video {
            bvid: "BV1flow".into(),
            aid: 1,
            title: "测试合集".into(),
            pic: String::new(),
            owner_name: "乐手".into(),
            owner_mid: 7,
            duration: 300,
            pages: vec![],
        };

        let first = resolver
            .resolve_for_playback(search_video.clone(), 1, Some(30280))
            .await
            .unwrap()
            .unwrap();
        assert!(!first.from_cache);
        assert_eq!(first.cid, 222);
        assert_eq!(first.quality_id, 30280);
        assert!(PathBuf::from(&first.local_path).exists());

        server.await.unwrap();

        // 服务器已关闭：第二次点播同一分P必须通过索引零网络直接命中缓存
        let with_pages = Video {
            pages: vec![
                Page {
                    cid: 111,
                    page: 1,
                    part: "第一首".into(),
                    duration: 120,
                },
                Page {
                    cid: 222,
                    page: 2,
                    part: "第二首".into(),
                    duration: 180,
                },
            ],
            ..search_video
        };
        let second = resolver
            .resolve_for_playback(with_pages, 1, Some(30280))
            .await
            .unwrap()
            .unwrap();
        assert!(second.from_cache);
        assert_eq!(second.local_path, first.local_path);
        assert_eq!(playurl_hits.load(Ordering::SeqCst), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 索引中的 302 网页应触发重下。主地址再返回网页时改用备用地址，跳转后仍须保留 B 站来源头。
    #[tokio::test]
    async fn repairs_indexed_redirect_page_and_reuses_verified_backup() {
        /// 复现旧版误存的重定向网页，响应体不带链接或凭据。
        const PAGE: &[u8] = b"<html>\r\n<head><title>302 Found</title></head>\r\n<body>\r\n<center><h1>302 Found</h1></center>\r\n<hr><center>openresty</center>\r\n</body>\r\n</html>\r\n";
        assert_eq!(PAGE.len(), 142);
        let root = sandbox_dir("repair");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(root.join("session.json")),
            ClientConfig {
                warmup_url: format!("{base}/warmup"),
                min_request_interval: Duration::ZERO,
                max_retries: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let api = BiliApi::with_base_url(client.clone(), base.clone());
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let db = LibraryDb::open_at(root.join("library.db")).unwrap();
        let resolver = AudioResolver::new(client, api, cache.clone(), db.clone());
        let video = Video {
            bvid: "BVrepair".into(),
            aid: 1,
            title: "合集".into(),
            pic: String::new(),
            owner_name: String::new(),
            owner_mid: 0,
            duration: 60,
            pages: vec![Page {
                cid: 222,
                page: 52,
                part: "指定分 P".into(),
                duration: 60,
            }],
        };
        let path = cache.path_for(&video.bvid, 222, 30280, "mp4a.40.2");
        std::fs::write(&path, PAGE).unwrap();
        resolver.remember_index(&video, &video.pages[0], 30280, "mp4a.40.2", 192000, &path);
        assert!(db
            .find_cached_track(&video.bvid, 222, None, cache.get_cache_dir())
            .unwrap()
            .is_none());
        let server = tokio::spawn(async move {
            let tracks = serde_json::json!({"code":0,"data":{"dash":{"audio":[{
                "id":30280, "codecs":"mp4a.40.2", "baseUrl":format!("{base}/primary"),
                "backupUrl":[format!("{base}/backup")]
            }]}}})
            .to_string();
            for (route, body) in [
                ("/warmup", b"ok".as_slice()),
                (
                    "/x/player/playurl?bvid=BVrepair&cid=222&",
                    tracks.as_bytes(),
                ),
                ("/primary", PAGE),
                ("/backup", PAGE),
                ("/media", b"repaired"),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 2048];
                let n = socket.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]);
                assert!(request.starts_with(&format!("GET {route}")));
                if matches!(route, "/primary" | "/backup" | "/media") {
                    let headers = request.to_ascii_lowercase();
                    assert!(headers.contains("\r\nreferer: https://www.bilibili.com/\r\n"));
                    assert!(!headers.contains("\r\norigin:"));
                    assert!(!headers.contains("\r\ncookie:"));
                }
                if route == "/backup" {
                    let header = format!("HTTP/1.1 302 Found\r\nLocation: /media\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", body.len());
                    socket.write_all(header.as_bytes()).await.unwrap();
                    socket.write_all(body).await.unwrap();
                } else if route == "/media" {
                    socket.write_all(&audio_response(body)).await.unwrap();
                } else {
                    // 主地址返回 200 和网页正文，即使缺少 Content-Type 也应回退。
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(header.as_bytes()).await.unwrap();
                    socket.write_all(body).await.unwrap();
                }
            }
        });
        let result = resolver
            .resolve_for_playback(video.clone(), 0, Some(30280))
            .await
            .unwrap()
            .unwrap();
        assert!(!result.from_cache);
        assert_eq!(result.cid, 222);
        assert_eq!(std::fs::read(&path).unwrap(), audio_sample(b"repaired"));
        server.await.unwrap();
        let rows = db.get_cached_tracks(cache.get_cache_dir()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].cid, rows[0].page_index), (222, 52));
        assert_eq!(rows[0].size_bytes, audio_sample(b"repaired").len() as i64);
        assert_eq!(std::fs::read_dir(cache.get_cache_dir()).unwrap().count(), 1);
        let replay = resolver
            .resolve_for_playback(video, 0, Some(30280))
            .await
            .unwrap()
            .unwrap();
        assert!(replay.from_cache);
        assert_eq!(replay.local_path, result.local_path);
        drop(resolver);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 只有低档音频有效时，默认 192K 离线请求失败仍可播放，且不得串到其他分 P。
    #[tokio::test]
    async fn offline_falls_back_only_within_cid() {
        let root = sandbox_dir("offline");
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(root.join("session.json")),
            ClientConfig {
                warmup_url: "http://127.0.0.1:0".into(),
                max_retries: 1,
                min_request_interval: Duration::ZERO,
                ..Default::default()
            },
        )
        .unwrap();
        let api = BiliApi::with_base_url(client.clone(), "http://127.0.0.1:0");
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let db = LibraryDb::open_at(root.join("library.db")).unwrap();
        let resolver = AudioResolver::new(client, api, cache.clone(), db);
        let video = Video {
            bvid: "BVdemo".into(),
            aid: 1,
            title: "合集".into(),
            pic: String::new(),
            owner_name: String::new(),
            owner_mid: 0,
            duration: 300,
            pages: vec![
                Page {
                    cid: 1,
                    page: 1,
                    part: "甲".into(),
                    duration: 120,
                },
                Page {
                    cid: 2,
                    page: 2,
                    part: "乙".into(),
                    duration: 180,
                },
            ],
        };
        let path = cache.path_for(&video.bvid, 2, 30216, "mp4a.40.2");
        std::fs::write(&path, audio_sample(b"fixture")).unwrap();
        let broken = cache.path_for(&video.bvid, 2, 30280, "mp4a.40.2");
        std::fs::write(&broken, b"<html>302 Found</html>").unwrap();
        resolver.remember_index(&video, &video.pages[1], 30280, "mp4a.40.2", 192000, &broken);
        let hit = resolver
            .resolve_for_playback(video.clone(), 1, Some(30280))
            .await
            .unwrap()
            .unwrap();
        assert!(hit.from_cache);
        assert_eq!((hit.cid, hit.quality_id), (2, 30216));
        assert!(resolver
            .resolve_for_playback(video, 0, Some(30280))
            .await
            .is_err());
        drop(resolver);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 等到首曲的回环请求在途再切歌，旧任务必须返回空值，不得覆盖新任务或残留临时文件。
    #[tokio::test]
    async fn cancels_previous_task_on_fast_switch() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let started = Arc::new(tokio::sync::Notify::new());
        let received = started.clone();

        let server = tokio::spawn(async move {
            for _ in 0..5 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let received = received.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    if first_line.starts_with("GET /warmup ") {
                        // 服务每条连接只处理一次请求，须明确告知客户端，避免复用正在关闭的预热连接。
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nok")
                            .await;
                    } else if first_line.contains("cid=1001") {
                        // 模拟第一首歌的慢响应
                        received.notify_one();
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        let body = serde_json::json!({
                            "code": 0,
                            "data": { "dash": { "audio": [{ "id": 30280, "bandwidth": 192000, "codecs": "mp4a.40.2", "baseUrl": format!("http://{addr}/slow.m4s") }] } }
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else if first_line.contains("cid=2002") {
                        let body = serde_json::json!({
                            "code": 0,
                            "data": { "dash": { "audio": [{ "id": 30280, "bandwidth": 192000, "codecs": "mp4a.40.2", "baseUrl": format!("http://{addr}/fast.m4s") }] } }
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else if first_line.starts_with("GET /fast.m4s ") {
                        let _ = socket.write_all(&audio_response(b"FAST")).await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let root = sandbox_dir("cancel");
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(root.join("session.json")),
            ClientConfig {
                min_request_interval: Duration::from_millis(0),
                max_retries: 1,
                base_backoff: Duration::from_millis(1),
                timeout: Duration::from_secs(5),
                warmup_url: format!("http://{addr}/warmup"),
            },
        )
        .unwrap();
        let api = BiliApi::with_base_url(client.clone(), format!("http://{addr}"));
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let db = LibraryDb::open_at(root.join("library.db")).unwrap();
        let resolver = AudioResolver::new(client, api, cache, db);

        let v1 = Video {
            bvid: "BV1slow".into(),
            aid: 1,
            title: "慢歌".into(),
            pic: String::new(),
            owner_name: "A".into(),
            owner_mid: 1,
            duration: 100,
            pages: vec![Page {
                cid: 1001,
                page: 1,
                part: "P1".into(),
                duration: 100,
            }],
        };
        let v2 = Video {
            bvid: "BV1fast".into(),
            aid: 2,
            title: "快歌".into(),
            pic: String::new(),
            owner_name: "B".into(),
            owner_mid: 2,
            duration: 120,
            pages: vec![Page {
                cid: 2002,
                page: 1,
                part: "P1".into(),
                duration: 120,
            }],
        };

        let r1_resolver = resolver.clone();
        let slow_task =
            tokio::spawn(async move { r1_resolver.resolve_for_playback(v1, 0, Some(30280)).await });

        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("首曲必须已开始请求音轨");
        let fast_res = resolver
            .resolve_for_playback(v2, 0, Some(30280))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(fast_res.cid, 2002);

        let slow_res = slow_task.await.unwrap().unwrap();
        assert!(slow_res.is_none(), "旧播放任务应被取消并返回 None");
        assert_eq!(
            std::fs::read(&fast_res.local_path).unwrap(),
            audio_sample(b"FAST")
        );
        assert_eq!(std::fs::read_dir(root.join("cache")).unwrap().count(), 1);

        server.abort();
        let _ = std::fs::remove_dir_all(&root);
    }
}
