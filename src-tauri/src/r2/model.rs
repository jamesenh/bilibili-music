//! 定义云盘 IPC 契约、对象筛选和命名规则，不持有连接或访问磁盘。

use ring::digest;
use serde::{Deserialize, Serialize};

use super::sign::hex;
use crate::models::{cache_file_name, is_plain_file_name, CachedTrackItem};

/// 单次上传限制为 512 MiB，避免异常文件长期占用串行上传队列。
const MAX_UPLOAD: u64 = 512 * 1024 * 1024;

/// 仅由连接命令或本机凭据库提供完整配置，不派生 Debug 或 Serialize，防止进入日志或响应。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct R2Config {
    /// 仅接受默认辖区的 Cloudflare 账户标识，禁止客户端传入请求地址。
    pub account_id: String,
    /// 当前连接唯一允许访问的桶。
    pub bucket: String,
    /// 可选的目录前缀，非空时会补齐末尾斜线。
    pub prefix: String,
    /// 访问密钥标识，随密钥一起存入系统凭据库。
    pub access_key_id: String,
    /// 仅供桌面端计算签名的密钥。
    pub secret_access_key: String,
}

/// 可安全返回给界面的连接摘要。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct R2Status {
    /// Cloudflare 账户标识。
    pub account_id: String,
    /// 正在浏览的存储桶。
    pub bucket: String,
    /// 桶内的根目录，空串表示整个桶。
    pub prefix: String,
}

/// 桌面连接摘要将本机选择和临时连接标识与云端歌曲资料隔离。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudConnection {
    /// 可展示的目标目录，不含任何访问密钥。
    #[serde(flatten)]
    pub location: R2Status,
    /// 每次成功连接重新生成，防止迟到的任务写入其他账户。
    pub connection_id: String,
    /// 当前设备是否为该目标开启了自动缓存。
    pub auto_cache: bool,
}

/// 已列出的非空音频文件，歌曲信息和封面都来自当前云存储。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct R2Track {
    /// 稳定区分不同账户、桶和完整路径，供队列和续播使用。
    pub id: String,
    /// 桶内的完整对象键，供同名曲目区分目录。
    pub key: String,
    /// 云端曲名，资料缺失时回退到文件名。
    pub title: String,
    /// 由云端歌曲资料提供的作者。
    pub artist: String,
    /// 音轨自身时长（秒），零表示由解码器确定。
    pub duration: i64,
    /// 当前清单授权的云端封面，无图时不返回标识。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_id: Option<String>,
    /// 远端实际字节数。
    pub size_bytes: u64,
}

/// 仅在当前点播期间有效的本地音频授权。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct R2Audio {
    /// 传给 convertFileSrc 的一次性文件标识，不能用于访问任意路径。
    pub local_path: String,
    /// WebView 打开本地音频分段使用的协议。
    pub protocol: &'static str,
}

impl R2Config {
    /// 规范目录和粘贴时的空白，先限制域名、路径和请求头的可用字符再构造请求。
    pub(super) fn validate(&mut self) -> Result<R2Status, String> {
        self.account_id = self.account_id.trim().to_ascii_lowercase();
        self.bucket = self.bucket.trim().to_owned();
        self.access_key_id = self.access_key_id.trim().to_owned();
        self.secret_access_key = self.secret_access_key.trim().to_owned();
        if self.account_id.len() != 32 || !self.account_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Cloudflare 账户 ID 应为 32 位十六进制字符".into());
        }
        if !(3..=63).contains(&self.bucket.len())
            || self.bucket.starts_with('-')
            || self.bucket.ends_with('-')
            || !self
                .bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("桶名应为 3 至 63 位小写字母、数字或中间的短横线".into());
        }
        if self.access_key_id.is_empty()
            || self.access_key_id.len() > 128
            || !self
                .access_key_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || self.secret_access_key.is_empty()
            || self.secret_access_key.len() > 256
            || !self.secret_access_key.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("请填写有效的 R2 访问密钥 ID 和密钥".into());
        }
        let prefix = self.prefix.trim().trim_matches('/');
        if prefix.len() > 1023 || !valid_path(prefix) {
            return Err("R2 目录过长或包含无效的路径段".into());
        }
        self.prefix = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        Ok(R2Status {
            account_id: self.account_id.clone(),
            bucket: self.bucket.clone(),
            prefix: self.prefix.clone(),
        })
    }
}

/// 排除会被请求地址规范化的目录段、反斜线和控制符。
fn valid_path(key: &str) -> bool {
    !key.contains('\\')
        && !key.chars().any(char::is_control)
        && !key.split('/').any(|part| matches!(part, "." | ".."))
}

/// 只允许媒体格式，不信任桶内对象自行声明的内容类型。
pub(super) fn audio_type(key: &str) -> Option<&'static str> {
    match key.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "m4a" => Some("audio/mp4"),
        "mp3" => Some("audio/mpeg"),
        "aac" => Some("audio/aac"),
        "flac" => Some("audio/flac"),
        "ogg" | "opus" => Some("audio/ogg"),
        "wav" => Some("audio/wav"),
        _ => None,
    }
}

impl R2Status {
    /// 按服务、账户、桶和规范化目录生成本机设置键，同名桶或相邻前缀互不继承。
    pub(super) fn destination_id(&self) -> String {
        let scope = format!("r2/{}/{}/{}", self.account_id, self.bucket, self.prefix);
        hex(digest::digest(&digest::SHA256, scope.as_bytes()).as_ref())
    }

    /// 只接受当前目录中的正常音频。分隔符不会出现在已校验的账户和桶名中。
    pub(super) fn track(&self, key: &str, size_bytes: u64) -> Option<R2Track> {
        if size_bytes == 0 || key.len() > 1024 || !key.starts_with(&self.prefix) || !valid_path(key)
        {
            return None;
        }
        audio_type(key)?;
        let stem = key.rsplit('/').next()?.rsplit_once('.')?.0;
        let title = stem
            .strip_suffix(']')
            .and_then(|s| s.rsplit_once(" [bm-"))
            .filter(|(name, tag)| {
                !name.is_empty() && tag.len() == 20 && tag.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .map_or(stem, |(name, _)| name);
        let identity = format!("{}/{}/{}", self.account_id, self.bucket, key);
        Some(R2Track {
            id: hex(digest::digest(&digest::SHA256, identity.as_bytes()).as_ref()),
            key: key.into(),
            artist: String::new(),
            duration: 0,
            cover_id: None,
            title: if title.trim().is_empty() {
                key.into()
            } else {
                title.into()
            },
            size_bytes,
        })
    }

    /// 将用户选择的纯文件名限制到当前前缀，返回目标对象键和可信 MIME 类型。
    pub(super) fn destination(
        &self,
        name: &str,
        size: u64,
    ) -> Result<(String, &'static str), String> {
        if !(1..=MAX_UPLOAD).contains(&size) {
            return Err("音频不能为空，单个文件不能超过 512 MiB".into());
        }
        // 给同目录的资料与封面保留对象名长度，不能先传完大文件才发现配套对象无处写入。
        if !is_plain_file_name(name)
            || !valid_path(name)
            || self.prefix.len() + name.len() + crate::cloud_library::COVER_SUFFIX.len() > 1024
        {
            return Err("音频文件名无效或云盘路径过长".into());
        }
        Ok((
            format!("{}{name}", self.prefix),
            audio_type(name).ok_or("不支持该音频格式")?,
        ))
    }
}

/// 使用分 P 标题和既有摘要生成可读、可重复上传的名称，过滤可能意外创建子目录的字符。
pub(super) fn cache_name(item: &CachedTrackItem) -> String {
    let name = if item.part.trim().is_empty() {
        &item.title
    } else {
        &item.part
    };
    let title: String = name
        .trim()
        .chars()
        .take(160)
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let title = if title.is_empty() {
        "未命名音频"
    } else {
        &title
    };
    let file_name = cache_file_name(&item.bvid, item.cid, item.quality_id, &item.codec);
    format!("{title} [bm-{}].m4a", file_name.trim_end_matches(".m4a"))
}

#[cfg(test)]
mod tests {
    //! 验证只读清单、上传路径边界和非敏感 IPC 字段。
    use super::*;

    /// 固定的展示字段不包含任何凭据。
    fn status() -> R2Status {
        R2Status {
            account_id: "a".repeat(32),
            bucket: "media".into(),
            prefix: "音乐/".into(),
        }
    }

    /// 不同目录同名曲目必须独立，不能播放空文件、越界文件和任意网页。
    #[test]
    fn only_lists_non_empty_audio_under_prefix() {
        let drive = status();
        let song = drive.track("音乐/甲/新歌.MP3", 42).unwrap();
        assert_eq!(song.title, "新歌");
        assert_ne!(song.id, drive.track("音乐/乙/新歌.MP3", 42).unwrap().id);
        assert!(drive.track("音乐/空.mp3", 0).is_none());
        for key in ["音乐/../歌.mp3", "音乐/页面.html", "音乐2/歌.mp3", "音乐/"] {
            assert!(drive.track(key, 1).is_none());
        }
        assert_eq!(serde_json::to_value(&song).unwrap()["sizeBytes"], 42);
    }

    /// 上传必须是已选音频的文件名，不能借本机路径指定读取来源或远端目录。
    #[test]
    fn upload_names_and_sizes_are_bounded() {
        let drive = status();
        for name in [r"C:\song.mp3", "../歌.m4a", "dir/x.wav", "a.txt", "a\0.mp3"] {
            assert!(drive.destination(name, 1).is_err());
        }
        assert!(drive.destination("a.wav", 0).is_err());
        assert!(drive.destination("a.wav", MAX_UPLOAD + 1).is_err());
        assert_eq!(
            drive.destination("歌 #1.flac", MAX_UPLOAD).unwrap(),
            ("音乐/歌 #1.flac".into(), "audio/flac")
        );
    }
}
