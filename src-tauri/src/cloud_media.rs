//! 从授权文件句柄提取曲目信息，或匿名获取 B 站缓存对应的封面，隔离本地路径和账号凭据。

mod image;

use std::fs::File;
use std::io::Seek;
use std::sync::OnceLock;
use std::time::Duration;

use lofty::picture::PictureType;
use lofty::prelude::{AudioFile, ItemKey, TaggedFileExt};
use reqwest::{Client, StatusCode, Url};

use crate::models::upgrade_https_url;
pub(crate) use image::{cover_mime, MAX_COVER_BYTES};

/// 本地音频可选的展示信息。缺失项由调用方使用曲库、文件名或播放器的探测结果补充。
#[derive(Default)]
pub(crate) struct MediaInfo {
    /// 内嵌曲名，缺失时为空。
    pub title: String,
    /// 优先使用曲目表演者，缺失时尝试专辑表演者。
    pub artist: String,
    /// 音频时长，单位为秒，未知时为零。
    pub duration: i64,
    /// 经字节检查的内嵌封面，绝不读取标签里指向文件或网络的链接。
    pub cover: Option<Vec<u8>>,
}

/// 在专用阻塞任务中按内容探测已写完的音频，避免临时文件扩展名影响容器识别。
/// 文件句柄与其克隆共享偏移，读取前后都回到开头，不得在上传流读取期间调用。
/// 格式损坏时返回空资料，保留正常上传音频的机会。
pub(crate) fn read_tags(mut file: File) -> MediaInfo {
    if file.rewind().is_err() {
        return MediaInfo::default();
    }
    let result = lofty::read_from(&mut file);
    let _ = file.rewind();
    let Ok(tagged) = result else {
        return MediaInfo::default();
    };

    // 同一文件可能同时具有 ID3v1 和 ID3v2，按字段回退才能保住只存在于旧标签的作者。
    let tags = tagged.primary_tag().into_iter().chain(
        tagged
            .tags()
            .iter()
            .filter(|tag| tag.tag_type() != tagged.primary_tag_type()),
    );
    let field = |keys: &[ItemKey]| {
        keys.iter()
            .find_map(|&key| {
                tags.clone()
                    .flat_map(|tag| tag.get_strings(key))
                    .find_map(|value| {
                        // 限制脏标签的显示长度，不把换行或控制符传入云端清单。
                        let text: String = value
                            .trim()
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(512)
                            .collect();
                        (!text.is_empty()).then_some(text)
                    })
            })
            .unwrap_or_default()
    };
    let pictures = tags.clone().flat_map(|tag| tag.pictures());
    // 文件可能附有背面、歌词图或无效的外链图片，优先取能实际显示的正面封面。
    let cover = pictures
        .clone()
        .filter(|picture| picture.pic_type() == PictureType::CoverFront)
        .chain(pictures.filter(|picture| picture.pic_type() != PictureType::CoverFront))
        .map(|picture| picture.data())
        .find(|bytes| cover_mime(bytes).is_some())
        .map(<[u8]>::to_vec);
    MediaInfo {
        title: field(&[ItemKey::TrackTitle]),
        artist: field(&[
            ItemKey::TrackArtist,
            ItemKey::TrackArtists,
            ItemKey::AlbumArtist,
        ]),
        duration: tagged.properties().duration().as_secs_f64().round() as i64,
        cover,
    }
}

/// 只接收缓存记录中 B 站图片节点的普通路径，禁止携带用户信息、端口或签名参数。
fn trusted_cover(raw: &str) -> Option<Url> {
    let value = upgrade_https_url(raw);
    if value.len() > 2048 || value.contains('\\') || value.chars().any(char::is_control) {
        return None;
    }
    // URL 解析会移除显式默认端口和空用户名，所以在解析前也要逐字核对主机段。
    let (authority, _) = value.strip_prefix("https://")?.split_once('/')?;
    let url = Url::parse(&value).ok()?;
    let host = url.host_str()?;
    (matches!(host, "i0.hdslb.com" | "i1.hdslb.com" | "i2.hdslb.com")
        && authority.eq_ignore_ascii_case(host)
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path() != "/")
        .then_some(url)
}

/// 单独维护图片连接池，禁止重定向、自动传递会话和压缩响应导致的长度歧义。
fn cover_client() -> reqwest::ClientBuilder {
    Client::builder()
        .cookie_store(false)
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
}

/// 获取已在本机曲库记录的 B 站图片，独立于 R2 上传和 B 站接口鉴权。
///
/// # Errors
/// 非图片节点、超时、超限或格式异常时返回不含原始地址的提示。
pub(crate) async fn fetch_cover(url: &str) -> Result<Vec<u8>, String> {
    /// 只有通过地址校验的 HTTPS 请求会复用静态池。
    static CLIENT: OnceLock<Result<Client, &'static str>> = OnceLock::new();
    let url = trusted_cover(url).ok_or("B 站封面地址不受支持")?;
    let client = CLIENT
        .get_or_init(|| {
            cover_client()
                .https_only(true)
                .build()
                .map_err(|_| "封面客户端初始化失败")
        })
        .as_ref()
        .map_err(|&message| message)?;
    download_cover(client, url).await
}

/// 桌面冒烟仅接受测试服务端口，固定本机路径并禁用代理，不能传入任意 URL。
#[cfg(any(test, debug_assertions))]
pub(crate) async fn fetch_loopback_cover(port: u16) -> Result<Vec<u8>, String> {
    let client = cover_client()
        .no_proxy()
        .build()
        .map_err(|_| "回环客户端初始化失败")?;
    let url = Url::parse(&format!("http://127.0.0.1:{port}/cover")).map_err(|_| "回环地址无效")?;
    download_cover(&client, url).await
}

/// 同时校验声明长度和实际接收字节，分块响应也无法绕过上限，错误正文不进入界面。
async fn download_cover(client: &Client, url: Url) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .header(reqwest::header::REFERER, "https://www.bilibili.com/")
        .header(reqwest::header::ACCEPT, "image/webp,image/jpeg,image/png")
        .send()
        .await
        .map_err(|_| "获取 B 站封面失败，请检查网络")?;
    if response.status() != StatusCode::OK {
        return Err(format!(
            "获取封面失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    let length = response.content_length().unwrap_or(0);
    if length > MAX_COVER_BYTES as u64 {
        return Err("封面超过 2 MiB".into());
    }
    let mut bytes = Vec::with_capacity(length as usize);
    while let Some(chunk) = response.chunk().await.map_err(|_| "封面下载中断")? {
        if chunk.len() > MAX_COVER_BYTES - bytes.len() {
            return Err("封面超过 2 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    cover_mime(&bytes).ok_or("封面格式或大小不受支持")?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;
