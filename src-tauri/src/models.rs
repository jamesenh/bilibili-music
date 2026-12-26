//! 定义前后端传输模型与纯标题、URL、缓存键处理逻辑，不依赖Tauri或网络运行时。

use serde::{Deserialize, Serialize};
use std::path::Path;

/// 常见音轨的 `(quality_id, codec)` 组合，按音质从高到低排列，用于免请求盲查缓存。
pub const KNOWN_QUALITIES: &[(i32, &str)] = &[
    (30280, "mp4a.40.2"),
    (30232, "mp4a.40.2"),
    (30216, "mp4a.40.2"),
];

/// 默认分P序号（从1开始），用于反序列化缺省字段时的兜底。
fn default_page_index() -> i32 {
    1
}

/// 表示一首分P曲目，cid与时长均属于该分P。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub cid: i64,
    pub page: i32,
    pub part: String,
    pub duration: i64,
}

/// 表示视频元数据及详情接口补全的分P列表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    pub bvid: String,
    pub aid: i64,
    pub title: String,
    pub pic: String,
    pub owner_name: String,
    pub owner_mid: i64,
    pub duration: i64,
    #[serde(default)]
    pub pages: Vec<Page>,
}

/// 本机歌单的侧栏摘要，打开歌单时再读取各分 P 的元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistSummary {
    /// 本地曲库分配的稳定标识，与 B 站收藏夹编号无关。
    pub id: i64,
    /// 已去除首尾空白的歌单名。
    pub name: String,
    /// 按视频和 cid 去重后的分 P 数量。
    pub track_count: usize,
}

/// 单次排序只允许和相邻曲目交换，避免按过期的前端下标覆盖整个歌单。
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaylistDirection {
    /// 与上一首交换。
    Up,
    /// 与下一首交换。
    Down,
}

/// 表示一页搜索结果及其分页统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub videos: Vec<Video>,
    pub page: i32,
    pub total_pages: i32,
    pub total: i64,
}

/// 表示playurl返回的一档音频流与编码信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrack {
    /// 音质档位ID，例如 30280(192K)、30232(132K)、30216(64K)、30250(杜比)、30251(Hi-Res)。
    pub id: i32,
    pub bandwidth: i64,
    pub codecs: String,
    pub base_url: String,
    #[serde(default)]
    pub backup_urls: Vec<String>,
    #[serde(default)]
    pub is_lossless: bool,
    #[serde(default)]
    pub is_dolby: bool,
}

/// 表示一次音频解析与本地缓存完成后的播放载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedAudio {
    pub local_path: String,
    pub bvid: String,
    pub cid: i64,
    pub quality_id: i32,
    pub codec: String,
    pub bandwidth: i64,
    pub from_cache: bool,
}

/// 保存指定视频与cid最近一次播放的展示信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayHistoryItem {
    pub bvid: String,
    pub cid: i64,
    #[serde(default = "default_page_index")]
    pub page_index: i32,
    pub title: String,
    pub part: String,
    pub artist: String,
    pub cover: String,
    pub duration: i64,
    /// 最近播放的Unix毫秒时间戳。
    pub played_at: i64,
}

/// 保存指定分P与音质的缓存索引及本地路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedTrackItem {
    #[serde(default)]
    pub file_name: String,
    pub bvid: String,
    pub cid: i64,
    #[serde(default = "default_page_index")]
    pub page_index: i32,
    pub title: String,
    pub part: String,
    pub artist: String,
    pub cover: String,
    pub duration: i64,
    pub quality_id: i32,
    #[serde(default)]
    pub codec: String,
    #[serde(default)]
    pub bandwidth: i64,
    pub size_bytes: i64,
    /// 首次缓存的Unix毫秒时间戳。
    pub cached_at: i64,
    #[serde(default)]
    pub file_path: String,
}

/// 合集任务快照与Python共用表结构，进度按已完整落盘的分P统计。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadTask {
    pub bvid: String,
    pub title: String,
    pub total_pages: usize,
    pub done_pages: usize,
    pub bytes_done: u64,
    pub page_index: usize,
    pub state: String,
    pub error: String,
}

/// 用户可执行的任务操作，批量操作不需要指定视频。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskAction {
    Pause,
    Resume,
    Remove,
    PauseAll,
    ResumeAll,
    ClearDone,
}

/// 表示只读收藏夹的标识、名称、条目数与私密标记。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavFolder {
    pub id: i64,
    pub title: String,
    pub media_count: i32,
    #[serde(default)]
    pub is_private: bool,
}

/// 表示收藏夹的一页视频条目及翻页标记。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavPage {
    pub videos: Vec<Video>,
    pub media_id: i64,
    pub media_count: i32,
    pub has_more: bool,
}

/// 表示账号登录状态及可展示的公开资料，不携带凭据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInfo {
    pub is_login: bool,
    pub uname: String,
    pub mid: i64,
    pub avatar: String,
}

/// 复用原有账号资料的顶层字段，额外区分未保存会话和已被官网判定过期的会话。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountCheck {
    /// 检测开始时客户端是否持有可供验证的凭据。
    pub has_session: bool,
    /// 只传递公开资料和验证结果，网络异常通过命令错误返回。
    #[serde(flatten)]
    pub user: UserInfo,
}

/// 返回已知音质档位的标称码率（bit/s），用于接口未返回码率或盲查缓存时的兜底。
pub fn quality_fallback_bps(quality_id: i32) -> i64 {
    match quality_id {
        30216 => 64_000,
        30232 => 132_000,
        30280 => 192_000,
        30250 => 256_000,
        30251 => 1_000_000,
        _ => 0,
    }
}

/// 将B站封面或头像地址统一升级为https，避免桌面WebView拒绝加载协议相对或明文地址。
pub fn upgrade_https_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    }
}

/// 移除标题中的HTML高亮标签并还原常见实体，避免搜索高亮混入曲名。
pub fn clean_html_tags(input: &str) -> String {
    let mut stripped = String::with_capacity(input.len());
    let mut in_tag = false;

    for ch in input.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            stripped.push(ch);
        }
    }

    // 注意 &amp; 放在最后还原，避免双重转义如 &amp;quot; 被提前误解。
    stripped
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .trim()
        .to_string()
}

/// 计算标准FIPS 180-4 SHA-1的40位小写十六进制摘要。
///
/// 采用纯标准库实现，避免为了单一缓存键引入额外加密依赖，并与Python版
/// `hashlib.sha1` 保持字节级一致。
pub fn sha1_hex(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.as_chunks::<64>().0 {
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    format!("{h0:08x}{h1:08x}{h2:08x}{h3:08x}{h4:08x}")
}

/// 计算与Python版完全同构的缓存文件名（`<20位SHA-1>.m4a`）。
///
/// 键中包含 `cid` 与 `codec`，避免多P合集串歌以及同档位不同编码互相覆盖。
pub fn cache_file_name(bvid: &str, cid: i64, quality_id: i32, codec: &str) -> String {
    let raw = format!("{bvid}|{cid}|{quality_id}|{codec}");
    let digest = sha1_hex(raw.as_bytes());
    format!("{}.m4a", &digest[..20])
}

/// 校验缓存索引中的文件名是否为纯文件名，防止路径穿越删改缓存目录外的文件。
pub fn is_plain_file_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.contains('/') || name.contains('\\') || name.contains(':') {
        return false;
    }
    Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s == name)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    //! 验证纯标题清洗、URL升级、SHA-1缓存键、路径安全与JSON字段契约，不触网或碰磁盘。

    use super::{
        cache_file_name, clean_html_tags, is_plain_file_name, sha1_hex, upgrade_https_url,
        CachedTrackItem, PlayHistoryItem, PlaylistDirection, PlaylistSummary, UserInfo, Video,
    };

    /// 歌单数量字段与前端驼峰命名一致，调序方向只允许约定的两个值。
    #[test]
    fn playlist_summary_and_direction_match_ipc() {
        let summary = PlaylistSummary {
            id: 7,
            name: "晨间".into(),
            track_count: 3,
        };
        assert_eq!(
            serde_json::to_value(summary).unwrap(),
            serde_json::json!({"id": 7, "name": "晨间", "trackCount": 3})
        );
        assert!(matches!(
            serde_json::from_str::<PlaylistDirection>(r#""up""#),
            Ok(PlaylistDirection::Up)
        ));
        assert!(matches!(
            serde_json::from_str::<PlaylistDirection>(r#""down""#),
            Ok(PlaylistDirection::Down)
        ));
        assert!(serde_json::from_str::<PlaylistDirection>(r#""left""#).is_err());
    }

    /// 搜索关键词的高亮标签必须去掉，曲名中的中文保留。
    #[test]
    fn removes_search_highlight_tags() {
        assert_eq!(
            clean_html_tags("<em class=\"keyword\">晴天</em>现场"),
            "晴天现场"
        );
    }

    /// 常见HTML实体应还原为可读字符，且不把双重转义误拆。
    #[test]
    fn decodes_title_entities() {
        assert_eq!(
            clean_html_tags("&quot;歌&amp;曲&quot; &lt;现场&gt; &#39;"),
            "\"歌&曲\" <现场> '"
        );
    }

    /// 普通标题和空字符串不应被增删内容。
    #[test]
    fn preserves_plain_and_empty_titles() {
        assert_eq!(clean_html_tags("普通曲名"), "普通曲名");
        assert_eq!(clean_html_tags(""), "");
    }

    /// 协议相对和http地址必须统一升级为https。
    #[test]
    fn upgrades_cover_urls_to_https() {
        assert_eq!(
            upgrade_https_url("//i0.hdslb.com/bfs/archive/a.jpg"),
            "https://i0.hdslb.com/bfs/archive/a.jpg"
        );
        assert_eq!(
            upgrade_https_url("http://i1.hdslb.com/bfs/archive/b.jpg"),
            "https://i1.hdslb.com/bfs/archive/b.jpg"
        );
        assert_eq!(
            upgrade_https_url("https://i2.hdslb.com/c.jpg"),
            "https://i2.hdslb.com/c.jpg"
        );
    }

    /// SHA-1输出必须符合RFC 3174标准向量，确保与Python hashlib.sha1一致。
    #[test]
    fn sha1_matches_standard_vectors() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    /// 不同cid或不同codec必须生成不同缓存文件名，防止串歌和覆盖。
    #[test]
    fn cache_file_name_isolates_cid_and_codec() {
        let p1 = cache_file_name("BV1xx411c7mD", 1001, 30280, "mp4a.40.2");
        let p2 = cache_file_name("BV1xx411c7mD", 1002, 30280, "mp4a.40.2");
        let flac = cache_file_name("BV1xx411c7mD", 1001, 30251, "fLaC");
        let empty_codec = cache_file_name("BV1xx411c7mD", 1001, 30280, "");

        // 20位摘要 + ".m4a"，与 Python hashlib.sha1(b"BV1xx411c7mD|1001|30280|mp4a.40.2").hexdigest()[:20] 逐字符一致
        assert_eq!(p1.len(), 24);
        assert_eq!(p1, "4f2d7fc73e6a87a60a2e.m4a");
        assert!(p1.ends_with(".m4a"));
        assert_ne!(p1, p2);
        assert_ne!(p1, flac);
        assert_ne!(p1, empty_codec);
    }

    /// 路径穿越字符必须被判定为非法缓存文件名。
    #[test]
    fn rejects_path_traversal_file_names() {
        assert!(is_plain_file_name("0123456789abcdef0123.m4a"));
        assert!(!is_plain_file_name(""));
        assert!(!is_plain_file_name(".."));
        assert!(!is_plain_file_name("../a.m4a"));
        assert!(!is_plain_file_name("..\\a.m4a"));
        assert!(!is_plain_file_name("C:\\a.m4a"));
    }

    /// 前后端传输结构体必须统一序列化为camelCase，避免前端读取undefined。
    #[test]
    fn serializes_models_as_camel_case() {
        let history = PlayHistoryItem {
            bvid: "BV1test".into(),
            cid: 123,
            page_index: 2,
            title: "标题".into(),
            part: "分P2".into(),
            artist: "UP".into(),
            cover: "https://example.com/a.jpg".into(),
            duration: 210,
            played_at: 1_700_000_000_000,
        };
        let v = serde_json::to_value(&history).unwrap();
        assert_eq!(
            v.get("playedAt").and_then(|x| x.as_i64()),
            Some(1_700_000_000_000)
        );
        assert_eq!(v.get("pageIndex").and_then(|x| x.as_i64()), Some(2));
        assert!(v.get("played_at").is_none());

        let cached = CachedTrackItem {
            file_name: "abc.m4a".into(),
            bvid: "BV1test".into(),
            cid: 123,
            page_index: 1,
            title: "标题".into(),
            part: "分P1".into(),
            artist: "UP".into(),
            cover: String::new(),
            duration: 180,
            quality_id: 30280,
            codec: "mp4a.40.2".into(),
            bandwidth: 192_000,
            size_bytes: 4096,
            cached_at: 1_700_000_000_000,
            file_path: "/tmp/abc.m4a".into(),
        };
        let cv = serde_json::to_value(&cached).unwrap();
        assert_eq!(cv.get("qualityId").and_then(|x| x.as_i64()), Some(30280));
        assert_eq!(cv.get("sizeBytes").and_then(|x| x.as_i64()), Some(4096));
        assert_eq!(
            cv.get("cachedAt").and_then(|x| x.as_i64()),
            Some(1_700_000_000_000)
        );
        assert_eq!(cv.get("fileName").and_then(|x| x.as_str()), Some("abc.m4a"));
        assert_eq!(
            cv.get("filePath").and_then(|x| x.as_str()),
            Some("/tmp/abc.m4a")
        );

        let video = Video {
            bvid: "BV1test".into(),
            aid: 1,
            title: "曲目".into(),
            pic: String::new(),
            owner_name: "歌手".into(),
            owner_mid: 42,
            duration: 100,
            pages: vec![],
        };
        let vv = serde_json::to_value(&video).unwrap();
        assert_eq!(vv.get("ownerName").and_then(|x| x.as_str()), Some("歌手"));
        assert_eq!(vv.get("ownerMid").and_then(|x| x.as_i64()), Some(42));

        let user = UserInfo {
            is_login: true,
            uname: "tester".into(),
            mid: 99,
            avatar: String::new(),
        };
        let uv = serde_json::to_value(&user).unwrap();
        assert_eq!(uv.get("isLogin").and_then(|x| x.as_bool()), Some(true));
    }
}
