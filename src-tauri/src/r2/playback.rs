//! 按 WebView 的 Range 请求读取当前授权曲目，每次只保留一段私有本地文件。

use std::{io::SeekFrom, sync::Arc};

use tauri::http::{header, Method, Request, Response};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::{watch, Mutex},
};

use super::{model::audio_type, nonce, Object, R2Audio, R2Drive, Session};

/// 只绑定桌面主窗口的自定义协议，不监听本机端口，不向 WebView 传递 S3 地址。
pub const PROTOCOL: &str = "r2audio";
/// 按 1 MiB 对齐远端请求，复用 WebView 探测文件头或重复读取的相邻字节。
const BLOCK: u64 = 1024 * 1024;
/// 本地临时文件错误统一收敛，避免将用户路径暴露给前端。
const FILE_ERROR: &str = "无法准备云盘音频分段，请检查临时目录权限和可用空间";

/// 播放中的唯一可读文件窗口，绝不向现有缓存索引发布不完整的歌曲。
struct Segment {
    /// 当前分段在完整音频中的起始字节，含该位置。
    start: u64,
    /// 临时文件只经本句柄访问，关闭时由系统释放。
    file: File,
}

impl Segment {
    /// 使用临时句柄承载通过校验的分段，退出或切歌后不保留可复用的半首歌曲。
    async fn create(start: u64, bytes: &[u8]) -> Result<Self, String> {
        let mut file = super::private_file().await?;
        file.write_all(bytes).await.map_err(|_| FILE_ERROR)?;
        file.flush().await.map_err(|_| FILE_ERROR)?;
        Ok(Self { start, file })
    }
}

/// 当前选择绑定一份固定 ETag 的对象和随机本地名；切歌后旧地址不能再读取。
pub(super) struct Playing {
    /// 只将本地标识交给 convertFileSrc，不把对象键当文件路径。
    name: String,
    /// 请求只使用选中曲目时的连接。
    session: Arc<Session>,
    /// 已列出的对象快照，防止刷新清单时串歌。
    object: Object,
    /// 同时到达的重复 Range 请求共享同一个已校验分段。
    segment: Mutex<Option<Segment>>,
    /// 撤销后打断还在等待网络或磁盘的旧请求。
    cancelled: watch::Sender<bool>,
}

impl Playing {
    /// 提醒当前所有读取者丢弃旧结果。
    pub(super) fn cancel(&self) {
        self.cancelled.send_replace(true);
    }

    /// 读取同一分段内的闭区间，首次点播与拖动共用此路径。
    async fn read(&self, start: u64, end: u64) -> Result<Option<Vec<u8>>, String> {
        let mut cancel = self.cancelled.subscribe();
        tokio::select! {
            biased;
            _ = cancel.wait_for(|stopped| *stopped) => Ok(None),
            result = self.read_segment(start, end) => result.map(Some),
        }
    }

    /// 先完成定长区间的网络和文件写入，再替换旧窗口，失败时仍能重读上一段。
    async fn read_segment(&self, start: u64, end: u64) -> Result<Vec<u8>, String> {
        let base = start / BLOCK * BLOCK;
        let mut slot = self.segment.lock().await;
        if slot.as_ref().is_none_or(|segment| segment.start != base) {
            let last = base.saturating_add(BLOCK - 1).min(self.object.size - 1);
            let bytes = self
                .session
                .client
                .get_range(&self.object, base, last)
                .await?;
            *slot = Some(Segment::create(base, &bytes).await?);
        }
        let file = &mut slot.as_mut().ok_or(FILE_ERROR)?.file;
        file.seek(SeekFrom::Start(start - base))
            .await
            .map_err(|_| FILE_ERROR)?;
        let mut bytes = vec![0; (end - start + 1) as usize];
        file.read_exact(&mut bytes).await.map_err(|_| FILE_ERROR)?;
        Ok(bytes)
    }
}

/// 只支持媒体元素的单个字节范围，过长的区间截到分段末尾，避免整首读入内存。
fn range(value: &str, size: u64) -> Option<(u64, u64)> {
    let (left, right) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    let (start, end) = match (left, right) {
        ("", suffix) => (size.saturating_sub(suffix.parse().ok()?), last),
        (start, "") => (start.parse().ok()?, last),
        (start, end) => (start.parse().ok()?, last.min(end.parse().ok()?)),
    };
    let boundary = (start / BLOCK * BLOCK).saturating_add(BLOCK - 1);
    (start <= end).then_some((start, end.min(boundary)))
}

/// 失败响应无正文，禁止把远端错误、请求头或文件名透传给 WebView。
fn empty(status: u16) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .body(Vec::new())
        .expect("固定状态码有效")
}

impl R2Drive {
    /// 仅允许点播最近一次完整清单中的音频，先验证首段可读再将一次性本地名发给界面。
    pub async fn resolve(&self, id: &str) -> Result<Option<R2Audio>, String> {
        let playing = {
            let mut state = self.state.lock().await;
            let session = state.session.clone().ok_or("请先连接 R2 云盘")?;
            let object = session
                .catalog
                .lock()
                .await
                .objects
                .get(id)
                .cloned()
                .ok_or("云盘曲目已失效，请刷新列表")?;
            let playing = Arc::new(Playing {
                name: nonce()?,
                session,
                object,
                segment: Mutex::new(None),
                cancelled: watch::channel(false).0,
            });
            state.cancel();
            state.playing = Some(playing.clone());
            playing
        };
        let first = playing.read(0, 0).await;
        let mut state = self.state.lock().await;
        if !state
            .playing
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &playing))
        {
            return Ok(None);
        }
        if let Err(error) = first {
            state.cancel();
            return Err(error);
        }
        Ok(Some(R2Audio {
            local_path: playing.name.clone(),
            protocol: PROTOCOL,
        }))
    }

    /// 只处理主窗口已授权本地文件的 GET 和 HEAD，返回精确的区间长度供拖动定位。
    pub async fn serve(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        if request.method() != Method::GET && request.method() != Method::HEAD {
            return empty(405);
        }
        let Some(playing) = self.state.lock().await.playing.clone() else {
            return empty(404);
        };
        if request.uri().path().strip_prefix('/') != Some(playing.name.as_str()) {
            return empty(404);
        }
        let size = playing.object.size;
        let mime = audio_type(&playing.object.key).unwrap_or("application/octet-stream");
        let mut response = Response::builder()
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_TYPE, mime)
            .header("X-Content-Type-Options", "nosniff");
        if request.method() == Method::HEAD {
            return response
                .header(header::CONTENT_LENGTH, size)
                .body(Vec::new())
                .expect("文件大小有效");
        }
        let requested = request.headers().get(header::RANGE);
        let value = match requested {
            None => "bytes=0-",
            Some(value) => value.to_str().unwrap_or_default(),
        };
        let Some((start, end)) = range(value, size) else {
            return response
                .status(416)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Vec::new())
                .expect("范围总长有效");
        };
        // 部分 WebView 首次探测不带 Range；大文件只返回第一段并明确下一次可续读。
        if requested.is_some() || end + 1 < size {
            response = response
                .status(206)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        }
        match playing.read(start, end).await {
            Ok(Some(body)) => response
                .header(header::CONTENT_LENGTH, body.len())
                .body(body)
                .expect("区间长度有效"),
            Ok(None) => empty(410),
            Err(_) => empty(502),
        }
    }
}

#[cfg(test)]
mod tests {
    //! 检查拖动、尾部元数据探测和越界处理。
    use super::*;

    /// 支持从中间、尾部或文件头读取，并限制每个响应只包含当前分段。
    #[test]
    fn accepts_bounded_single_byte_ranges() {
        assert_eq!(range("bytes=0-", BLOCK * 2), Some((0, BLOCK - 1)));
        assert_eq!(range("bytes=12-50", 20), Some((12, 19)));
        assert_eq!(range("bytes=-4", 20), Some((16, 19)));
        assert_eq!(
            range(&format!("bytes={BLOCK}-"), BLOCK + 1),
            Some((BLOCK, BLOCK))
        );
        for value in [
            "bytes=-0",
            "bytes=20-",
            "bytes=-",
            "bytes=7-4",
            "bytes=1-2,4-5",
            "x=1-3",
        ] {
            assert_eq!(range(value, 20), None);
        }
    }
}
