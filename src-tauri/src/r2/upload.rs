//! 上传音频和同目录的独立歌曲资料，自动缓存与手动上传共用串行队列和条件写入。

use std::path::PathBuf;

use futures_util::stream;
use reqwest::Body;
use tokio::{
    fs::{self, File},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::{mpsc, OwnedSemaphorePermit},
    task::JoinHandle,
};

use super::{model::cache_name, nonce, R2Drive, Session};
use crate::{
    cache::open_audio,
    cloud_library::{SongInfo, COVER_SUFFIX, INFO_SUFFIX},
    cloud_media::{self, cover_mime},
    db::LibraryDb,
    models::{is_plain_file_name, CachedTrackItem},
};

/// 每次 IPC 最大 1 MiB，通道满时等待网络端消费下一片，限制长曲目内存用量。
const MAX_CHUNK: usize = 1024 * 1024;
/// 过期、未连接、跨连接的上传标识均不得复用。
const EXPIRED: &str = "本次文件上传已结束，请重新选择音频";
/// 不向用户展示数据库或文件系统的内部路径。
const INVALID_CACHE: &str = "本地音频缺失、已变更或不在缓存目录，请刷新后重试";

/// 临时文件只服务于内嵌标签读取，任务结束后系统自动释放。
const TEMP_ERROR: &str = "无法暂存音频以读取标签，请检查临时目录空间";

/// 一次用户主动选择的外部音频上传，使用分片及受控临时句柄，不接收本机路径。
pub(super) struct FileUpload {
    /// 用户选择的纯文件名，不含设备目录。
    name: String,
    /// 音频标签可能位于文件尾部，边上传边生成可寻址的临时副本。
    local: File,
    /// 音频、封面和信息文件全部处理后才释放上传名额。
    _permit: OwnedSemaphorePermit,
    /// 仅当前连接和本次文件有效的随机标识。
    id: String,
    /// 文件选择器给出的完整字节数。
    size: u64,
    /// 已按序接收的字节数，下一片必须从该位置开始。
    offset: u64,
    /// 单片缓冲，关闭时结束 HTTP 请求体。
    sender: mpsc::Sender<Vec<u8>>,
    /// 请求完成后保留远端确认，直到界面调用完成命令。
    task: JoinHandle<Result<bool, String>>,
}

impl Session {
    /// 两种上传方式互斥，避免多个页面同时向同一目标发送文件。
    fn reserve(&self) -> Result<OwnedSemaphorePermit, String> {
        self.slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| "已有文件正在上传，请稍后重试".into())
    }

    /// 仅当前连接可执行上传，成功或同名跳过后使首次连接时的清单快照失效。
    async fn put(&self, name: String, size: u64, body: Body) -> Result<bool, String> {
        let (key, mime) = self.status.destination(&name, size)?;
        let added = self.run(self.client.put(&key, mime, size, body)).await?;
        self.catalog.lock().await.initial = None;
        Ok(added)
    }

    /// 音频已在桶中但资料缺失时，分段逐字节比对后再补传，不能给别人的同名歌曲套用本机标签。
    async fn can_repair(&self, key: &str, size: u64, file: &mut File) -> Result<bool, String> {
        let id = self.status.track(key, size).ok_or("无法识别音频名称")?.id;
        let existing = {
            let catalog = self.catalog.lock().await;
            if catalog.objects.contains_key(&id) {
                match catalog.missing_info(&id) {
                    Some(obj) => obj,
                    None => return Ok(false),
                }
            } else {
                // 可能在音频写入后、资料写入前中断，当前清单尚未刷新。
                drop(catalog);
                let listing = self.client.list().await?;
                let info_key = format!("{key}{INFO_SUFFIX}");
                if listing.iter().any(|obj| obj.key == info_key) {
                    return Ok(false);
                }
                let Some(obj) = listing.into_iter().find(|obj| obj.key == key) else {
                    return Ok(false);
                };
                obj
            }
        };
        if existing.size != size {
            return Ok(false);
        }
        file.rewind().await.map_err(|_| INVALID_CACHE)?;
        let mut bytes = vec![0; MAX_CHUNK];
        for start in (0..size).step_by(MAX_CHUNK) {
            let end = (start + MAX_CHUNK as u64).min(size) - 1;
            let remote = self.client.get_range(&existing, start, end).await?;
            let local = &mut bytes[..remote.len()];
            file.read_exact(local).await.map_err(|_| INVALID_CACHE)?;
            if local != remote.as_slice() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// 先写封面再发布 JSON。每首歌独立条件写入，其他设备上传的对象不会被覆盖。
    async fn save_info(
        &self,
        key: &str,
        info: SongInfo,
        cover: Option<Vec<u8>>,
    ) -> Result<(), String> {
        if let Some(bytes) = cover {
            let mime = cover_mime(&bytes).ok_or("封面格式不支持")?;
            self.client
                .put(
                    &format!("{key}{COVER_SUFFIX}"),
                    mime,
                    bytes.len() as u64,
                    bytes.into(),
                )
                .await?;
        }
        let json = serde_json::to_vec(&info).map_err(|_| "无法生成云端曲目信息")?;
        self.client
            .put(
                &format!("{key}{INFO_SUFFIX}"),
                "application/json",
                json.len() as u64,
                json.into(),
            )
            .await?;
        Ok(())
    }
}

/// 同时核对曲库元数据与音频结构，拒绝越界路径和失效缓存，防止旧版错误页被上传到云盘。
async fn cached_source(
    db: LibraryDb,
    root: PathBuf,
    name: String,
) -> Result<(CachedTrackItem, File, u64), String> {
    if !is_plain_file_name(&name) || !name.ends_with(".m4a") {
        return Err(INVALID_CACHE.into());
    }
    let directory = root.clone();
    let item = tokio::task::spawn_blocking(move || db.cached_by_name(&name, &directory))
        .await
        .map_err(|_| "读取曲库任务中断")?
        .map_err(|_| "无法读取本地缓存索引")?
        .ok_or(INVALID_CACHE)?;
    let root = fs::canonicalize(root).await.map_err(|_| INVALID_CACHE)?;
    let path = root.join(&item.file_name);
    let meta = fs::symlink_metadata(&path)
        .await
        .map_err(|_| INVALID_CACHE)?;
    if !meta.is_file()
        || fs::canonicalize(&path)
            .await
            .map_err(|_| INVALID_CACHE)?
            .parent()
            != Some(&root)
    {
        return Err(INVALID_CACHE.into());
    }
    let validated = tokio::task::spawn_blocking(move || open_audio(&path))
        .await
        .map_err(|_| INVALID_CACHE)?
        .ok_or("本地缓存无效，请先播放该曲目以重新下载")?;
    let file = File::from_std(validated);
    let size = file.metadata().await.map_err(|_| INVALID_CACHE)?.len();
    if size == 0 || (item.size_bytes > 0 && size != item.size_bytes as u64) {
        return Err(INVALID_CACHE.into());
    }
    Ok((item, file, size))
}

impl R2Drive {
    /// 按已完成分 P 的实际索引上传，只有授权过的当前连接才接受自动任务。
    pub async fn upload_cached(
        &self,
        db: LibraryDb,
        root: PathBuf,
        file_name: String,
        auto_connection_id: Option<&str>,
    ) -> Result<bool, String> {
        let session = self.session().await?;
        if let Some(id) = auto_connection_id {
            if session.id != id || !*session.auto_cache.lock().await {
                return Err("自动缓存已关闭或云存储连接已更换".into());
            }
        }
        let _permit = session.reserve()?;
        let (item, mut file, size) = cached_source(db, root, file_name).await?;
        let name = cache_name(&item);
        let (key, _) = session.status.destination(&name, size)?;
        if auto_connection_id.is_some() {
            let id = session
                .status
                .track(&key, size)
                .ok_or("无法识别音频名称")?
                .id;
            if session.catalog.lock().await.already_shared(&id, size) {
                return Ok(false);
            }
        }
        let body = Body::from(file.try_clone().await.map_err(|_| INVALID_CACHE)?);
        let added = session.put(name, size, body).await?;
        session
            .run(async {
                if !added && !session.can_repair(&key, size, &mut file).await? {
                    return Ok(false);
                }
                let cover = if item.cover.trim().is_empty() {
                    None
                } else {
                    Some(self.cache_cover(&item.cover).await?)
                };
                session
                    .save_info(&key, SongInfo::from_cache(&item, size), cover)
                    .await?;
                // 已有音频补齐资料也是一次成功的上传，界面不应将其统计为完全跳过。
                Ok(true)
            })
            .await
    }

    /// 实际缓存封面只允许从可信图片域获取，桌面回环测试不能访问外网。
    async fn cache_cover(&self, url: &str) -> Result<Vec<u8>, String> {
        #[cfg(any(test, debug_assertions))]
        if let Some(&port) = self.port.get() {
            return cloud_media::fetch_loopback_cover(port).await;
        }
        cloud_media::fetch_cover(url).await
    }

    /// 验证目标后同时准备标签读取句柄和网络流，避免前端访问本机绝对路径。
    pub async fn begin_upload(&self, file_name: String, size: u64) -> Result<String, String> {
        let session = self.session().await?;
        session.status.destination(&file_name, size)?;
        let id = nonce()?;
        let mut slot = session.upload.lock().await;
        let permit = session.reserve()?;
        let local = super::private_file().await?;
        let (sender, receiver) = mpsc::channel::<Vec<u8>>(1);
        let body = Body::wrap_stream(stream::unfold(receiver, |mut receiver| async {
            receiver
                .recv()
                .await
                .map(|chunk| (Ok::<_, std::io::Error>(chunk), receiver))
        }));
        let owner = session.clone();
        let name = file_name.clone();
        let task = tokio::spawn(async move { owner.put(file_name, size, body).await });
        *slot = Some(FileUpload {
            name,
            local,
            _permit: permit,
            id: id.clone(),
            size,
            offset: 0,
            sender,
            task,
        });
        Ok(id)
    }

    /// 逐片核对偏移后再写入标签探测文件并发送到网络，禁止超出声明的总长度。
    pub async fn append_upload(&self, id: &str, offset: u64, bytes: &[u8]) -> Result<bool, String> {
        let session = self.session().await?;
        let mut slot = session.upload.lock().await;
        let file = slot.as_mut().filter(|f| f.id == id).ok_or(EXPIRED)?;
        if bytes.is_empty()
            || bytes.len() > MAX_CHUNK
            || offset != file.offset
            || bytes.len() as u64 > file.size - file.offset
        {
            return Err("上传分片不完整或顺序错误，请重新选择音频".into());
        }
        file.local.write_all(bytes).await.map_err(|_| TEMP_ERROR)?;
        file.offset += bytes.len() as u64;
        if file.sender.send(bytes.to_vec()).await.is_err() {
            // 远端提前返回时，旧版无资料的音频仍需接收完本地文件，才能比较后安全补传。
            let key = format!("{}{}", session.status.prefix, file.name);
            let id = session
                .status
                .track(&key, file.size)
                .ok_or("音频名称无效")?
                .id;
            return Ok(session.catalog.lock().await.missing_info(&id).is_some());
        }
        Ok(true)
    }

    /// 等待音频确认后读取用户选择文件的内嵌标签，只有配套资料也写入成功才通知界面。
    pub async fn finish_upload(&self, id: &str) -> Result<bool, String> {
        let session = self.session().await?;
        let mut slot = session.upload.lock().await;
        if slot.as_ref().is_none_or(|file| file.id != id) {
            return Err(EXPIRED.into());
        }
        let mut file = slot.take().ok_or(EXPIRED)?;
        drop(slot);
        drop(file.sender);
        let added = file.task.await.map_err(|_| "文件上传任务中断")??;
        if file.offset != file.size {
            return if added {
                Err("上传长度与所选音频不一致".into())
            } else {
                Ok(false)
            };
        }
        session
            .run(async {
                file.local.flush().await.map_err(|_| TEMP_ERROR)?;
                let (key, _) = session.status.destination(&file.name, file.size)?;
                if !added && !session.can_repair(&key, file.size, &mut file.local).await? {
                    return Ok(false);
                }
                let local = file.local.into_std().await;
                let tags = tokio::task::spawn_blocking(move || cloud_media::read_tags(local))
                    .await
                    .map_err(|_| "读取音频标签失败")?;
                let title = if tags.title.is_empty() {
                    file.name
                        .rsplit_once('.')
                        .map_or(file.name.as_str(), |(stem, _)| stem)
                } else {
                    &tags.title
                };
                let info = SongInfo::new(title, &tags.artist, tags.duration, file.size);
                session.save_info(&key, info, tags.cover).await?;
                Ok(true)
            })
            .await
    }

    /// 前端读取失败时仅中止对应文件，不影响其他连接或当前播放。
    pub async fn abort_upload(&self, id: &str) {
        if let Ok(session) = self.session().await {
            let mut slot = session.upload.lock().await;
            if slot.as_ref().is_some_and(|file| file.id == id) {
                if let Some(file) = slot.take() {
                    file.task.abort();
                    let _ = file.task.await;
                }
            }
        }
    }
}
