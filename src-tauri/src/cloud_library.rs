//! 与存储服务无关的云端歌曲资料格式。只依赖歌曲自身和相邻文件，不写设备路径或外部链接。

use serde::{Deserialize, Serialize};

use crate::models::CachedTrackItem;

/// 在音频原名后追加固定后缀，复制整个目录后仍能配对，重名的不同格式互不冲突。
pub(crate) const INFO_SUFFIX: &str = ".bilimusic.json";
/// 封面以原始图片字节保存，不接受来自 JSON 的任意地址或路径。
pub(crate) const COVER_SUFFIX: &str = ".bilimusic.cover";
/// 限制单曲信息文件的字节数，避免异常对象耗尽内存。
pub(crate) const MAX_INFO: u64 = 32 * 1024;

/// B 站分 P 的来源记录。只在上传本机缓存时写入，不携带本机数据库编号。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    /// 原视频的公开标识。
    bvid: String,
    /// 分 P 的实际标识，避免把同视频下不同歌曲合并。
    cid: i64,
    /// 从一开始的分 P 序号。
    page_index: i32,
    /// 合集标题，与单曲曲名分别保留。
    title: String,
    /// 已缓存音轨的实际音质。
    quality_id: i32,
    /// 音频编码。
    codec: String,
}

/// 每首歌独立更新自己的资料，避免多设备同时上传时竞争同一份总索引。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SongInfo {
    /// 格式版本，旧客户端遇到未知版本时仍能按文件名播放。
    version: u8,
    /// 曲名，优先使用具体分 P 标题或文件内嵌的标题。
    pub title: String,
    /// 作者或艺术家，未知时保留空值。
    pub artist: String,
    /// 单首歌的秒数，不使用合集总时长。
    pub duration: i64,
    /// 用于识别音频被其他设备替换后留下的旧资料。
    size_bytes: u64,
    /// 手动选择的普通音频不写入 B 站来源。
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<Source>,
}

/// 去掉异常控制字符并限制字符串长度，避免损坏的内嵌标签占用整个清单。
fn text(value: &str) -> String {
    value
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(512)
        .collect()
}

impl SongInfo {
    /// 从文件标签创建资料。缺失标题由调用方用不含目录的文件名回退。
    pub fn new(title: &str, artist: &str, duration: i64, size_bytes: u64) -> Self {
        Self {
            version: 1,
            title: text(title),
            artist: text(artist),
            duration: duration.clamp(0, i32::MAX as i64),
            size_bytes,
            source: None,
        }
    }

    /// 只提取分 P 展示和来源字段，避免序列化缓存路径、外部封面 URL 及设备信息。
    pub fn from_cache(item: &CachedTrackItem, size: u64) -> Self {
        let title = if item.part.trim().is_empty() {
            &item.title
        } else {
            &item.part
        };
        let mut info = Self::new(title, &item.artist, item.duration, size);
        info.source = Some(Source {
            bvid: text(&item.bvid),
            cid: item.cid,
            page_index: item.page_index,
            title: text(&item.title),
            quality_id: item.quality_id,
            codec: text(&item.codec),
        });
        info
    }

    /// 云端内容不可信，只读取受支持且匹配该音频长度的资料，错误不影响其他曲目。
    pub fn decode(bytes: &[u8], audio_size: u64) -> Option<Self> {
        if bytes.len() as u64 > MAX_INFO {
            return None;
        }
        let mut info: Self = serde_json::from_slice(bytes).ok()?;
        if info.version != 1
            || info.size_bytes != audio_size
            || !(0..=i32::MAX as i64).contains(&info.duration)
        {
            return None;
        }
        info.title = text(&info.title);
        info.artist = text(&info.artist);
        Some(info)
    }
}

#[cfg(test)]
mod tests {
    //! 不访问运行时，检查可以随音频目录复制的 JSON 契约和损坏资料降级。
    use super::*;

    /// 文件长度、版本和可显示字段必须同时有效，不能因未知版本展示旧歌信息。
    #[test]
    fn portable_metadata_requires_matching_file_and_version() {
        let song = SongInfo::new(" 歌名 ", "歌手", 123, 12);
        let mut value = serde_json::to_value(song).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"title":"歌名","artist":"歌手","duration":123,"version":1,"sizeBytes":12})
        );
        assert!(SongInfo::decode(&serde_json::to_vec(&value).unwrap(), 13).is_none());
        value["version"] = 2.into();
        assert!(SongInfo::decode(&serde_json::to_vec(&value).unwrap(), 12).is_none());
        assert!(SongInfo::decode(b"{}", 12).is_none());
    }
}
