//! B站接口纯JSON解析函数，不依赖网络客户端、本地存储或Tauri运行时。
//!
//! 解析列表时跳过缺少必要标识的单条脏数据，
//! 但接口业务错误码或完全没有可用音轨时返回明确错误。

use anyhow::{anyhow, Result};
use serde_json::Value;

use crate::models::{
    clean_html_tags, quality_fallback_bps, upgrade_https_url, AudioTrack, FavFolder, FavPage, Page,
    SearchResult, UserInfo, Video,
};

/// 收藏夹 `attr` 位域里表示私密收藏夹的标志位。
const PRIVATE_FOLDER_ATTR_BIT: i64 = 2;
/// 收藏夹条目中表示正常未失效的 `attr` 取值。
const FAV_ITEM_OK_ATTR: i64 = 0;
/// 收藏夹条目类型：视频稿件。
const FAV_ITEM_TYPE_VIDEO: i64 = 2;

/// 校验B站统一响应体中的业务错误码，非0时提取中文可读提示。
///
/// # Errors
/// 响应缺少 `code` 或 `code != 0` 时返回包含错误码与消息的错误。
pub fn check_api_code(root: &Value, context: &str) -> Result<()> {
    let code = root.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code == 0 {
        return Ok(());
    }
    let msg = root
        .get("message")
        .or_else(|| root.get("msg"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if msg.is_empty() {
        Err(anyhow!("{context}失败 (code: {code})"))
    } else {
        Err(anyhow!("{context}失败 (code: {code}, {msg})"))
    }
}

/// 将时长字符串或秒数转换为总秒数，支持 `mm:ss`、`hh:mm:ss` 与纯数字文本。
pub fn parse_duration_str(s: &str) -> i64 {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if !trimmed.contains(':') {
        return trimmed.parse::<i64>().unwrap_or(0).max(0);
    }

    let parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() == 2 {
        let m: i64 = parts[0].trim().parse().unwrap_or(0);
        let sec: i64 = parts[1].trim().parse().unwrap_or(0);
        (m * 60 + sec).max(0)
    } else if parts.len() == 3 {
        let h: i64 = parts[0].trim().parse().unwrap_or(0);
        let m: i64 = parts[1].trim().parse().unwrap_or(0);
        let sec: i64 = parts[2].trim().parse().unwrap_or(0);
        (h * 3600 + m * 60 + sec).max(0)
    } else {
        0
    }
}

/// 从任意JSON字段解析时长秒数，兼容整数、浮点与冒号分隔文本。
fn parse_duration_value(val: Option<&Value>) -> i64 {
    match val {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0)
            .max(0),
        Some(Value::String(s)) => parse_duration_str(s),
        _ => 0,
    }
}

/// 解析 `/x/web-interface/search/type` 的完整JSON响应。
///
/// # Errors
/// 接口业务码非0时返回错误；搜索结果为空视为正常空列表。
pub fn parse_search_response(root: &Value, requested_page: i32) -> Result<SearchResult> {
    check_api_code(root, "B站搜索接口")?;

    let data = root.get("data").unwrap_or(&Value::Null);
    let mut videos = Vec::new();
    if let Some(results) = data.get("result").and_then(|r| r.as_array()) {
        for item in results {
            // 搜索结果偶尔混入番剧、课程等非视频条目，按 type 过滤
            if let Some(item_type) = item.get("type").and_then(|v| v.as_str()) {
                if !item_type.is_empty() && item_type != "video" {
                    continue;
                }
            }

            let bvid = item
                .get("bvid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if bvid.is_empty() {
                continue;
            }

            let aid = item.get("aid").and_then(|v| v.as_i64()).unwrap_or(0);
            let raw_title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let raw_author = item.get("author").and_then(|v| v.as_str()).unwrap_or("");
            let pic = item
                .get("pic")
                .and_then(|v| v.as_str())
                .map(upgrade_https_url)
                .unwrap_or_default();
            let owner_mid = item.get("mid").and_then(|v| v.as_i64()).unwrap_or(0);
            let duration = parse_duration_value(item.get("duration"));

            videos.push(Video {
                bvid: bvid.to_string(),
                aid,
                title: clean_html_tags(raw_title),
                pic,
                owner_name: clean_html_tags(raw_author),
                owner_mid,
                duration,
                // 搜索接口不返回完整分P列表，点播或打开选集时再由 view 接口补齐
                pages: Vec::new(),
            });
        }
    }

    let page = data
        .get("page")
        .and_then(|v| v.as_i64())
        .map(|p| p as i32)
        .filter(|&p| p > 0)
        .unwrap_or(requested_page.max(1));
    let total_pages = data
        .get("numPages")
        .and_then(|v| v.as_i64())
        .map(|p| p as i32)
        .unwrap_or(1)
        .max(1);
    let total = data
        .get("numResults")
        .and_then(|v| v.as_i64())
        .unwrap_or(videos.len() as i64)
        .max(0);

    Ok(SearchResult {
        videos,
        page,
        total_pages,
        total,
    })
}

/// 解析 `/x/web-interface/view` 的完整JSON响应并补齐分P列表。
///
/// 遵守多P领域铁律：保留每个分P独立的 `cid` 与 `duration`；当 `pages` 缺失时
/// 退回视频级 `cid` 组装单P兜底。
///
/// # Errors
/// 接口业务码非0或缺少 `data` 对象时返回错误。
pub fn parse_video_detail(root: &Value, fallback_bvid: &str) -> Result<Video> {
    check_api_code(root, "获取视频详情")?;

    let data = root
        .get("data")
        .filter(|v| v.is_object())
        .ok_or_else(|| anyhow!("获取视频详情失败：响应缺少 data 字段"))?;

    let bvid = data
        .get("bvid")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_bvid)
        .to_string();
    let aid = data.get("aid").and_then(|v| v.as_i64()).unwrap_or(0);
    let raw_title = data.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let pic = data
        .get("pic")
        .and_then(|v| v.as_str())
        .map(upgrade_https_url)
        .unwrap_or_default();

    let owner = data.get("owner");
    let owner_name = owner
        .and_then(|o| o.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let owner_mid = owner
        .and_then(|o| o.get("mid"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let duration = parse_duration_value(data.get("duration"));

    let mut pages = Vec::new();
    if let Some(pages_arr) = data.get("pages").and_then(|p| p.as_array()) {
        for p in pages_arr {
            let cid = p.get("cid").and_then(|v| v.as_i64()).unwrap_or(0);
            if cid <= 0 {
                continue;
            }
            let page_no = p
                .get("page")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .filter(|&n| n > 0)
                .unwrap_or((pages.len() + 1) as i32);
            let raw_part = p.get("part").and_then(|v| v.as_str()).unwrap_or("").trim();
            let part = if raw_part.is_empty() {
                format!("第 {page_no} P")
            } else {
                raw_part.to_string()
            };
            let dur = parse_duration_value(p.get("duration"));

            pages.push(Page {
                cid,
                page: page_no,
                part,
                duration: dur,
            });
        }
    }

    // 分P列表为空时，退回视频级 cid 构造单P兜底，避免无法播放。
    if pages.is_empty() {
        let fallback_cid = data.get("cid").and_then(|v| v.as_i64()).unwrap_or(0);
        if fallback_cid > 0 {
            pages.push(Page {
                cid: fallback_cid,
                page: 1,
                part: clean_html_tags(raw_title),
                duration,
            });
        }
    }

    Ok(Video {
        bvid,
        aid,
        title: clean_html_tags(raw_title),
        pic,
        owner_name,
        owner_mid,
        duration,
        pages,
    })
}

/// 从单条DASH音频JSON对象构造 `AudioTrack`，兼容camelCase与snake_case字段。
fn parse_single_track(item: &Value, is_lossless: bool, is_dolby: bool) -> Option<AudioTrack> {
    let mut backup_urls: Vec<String> = item
        .get("backupUrl")
        .or_else(|| item.get("backup_url"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let primary = item
        .get("baseUrl")
        .or_else(|| item.get("base_url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");

    let base_url = if !primary.is_empty() {
        primary.to_string()
    } else if !backup_urls.is_empty() {
        // 主地址缺失时使用第一条备用地址顶上，并从备用列表中移出避免重复尝试
        backup_urls.remove(0)
    } else {
        return None;
    };

    let id = item.get("id").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let raw_bw = item.get("bandwidth").and_then(|v| v.as_i64()).unwrap_or(0);
    let bandwidth = if raw_bw > 0 {
        raw_bw
    } else {
        quality_fallback_bps(id)
    };
    let codecs = item
        .get("codecs")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Some(AudioTrack {
        id,
        bandwidth,
        codecs,
        base_url,
        backup_urls,
        is_lossless,
        is_dolby,
    })
}

/// 解析 `/x/player/playurl` 的完整JSON响应，返回按码率从高到低排序的DASH音轨列表。
///
/// 兼容常规 `dash.audio`、无损 `dash.flac.audio` 与杜比 `dash.dolby.audio`。
///
/// # Errors
/// 接口业务码非0，或响应中没有任何可用音频流时返回错误。
pub fn parse_audio_tracks(root: &Value, bvid: &str) -> Result<Vec<AudioTrack>> {
    check_api_code(root, "获取音频 playurl")?;

    let dash = root.get("data").and_then(|d| d.get("dash"));
    let mut tracks = Vec::new();

    if let Some(dash_obj) = dash {
        if let Some(audio_arr) = dash_obj.get("audio").and_then(|a| a.as_array()) {
            for item in audio_arr {
                if let Some(track) = parse_single_track(item, false, false) {
                    tracks.push(track);
                }
            }
        }

        // dash.flac.audio 是单个对象而非数组，需要单独提取
        if let Some(flac_audio) = dash_obj
            .get("flac")
            .and_then(|f| f.get("audio"))
            .filter(|v| v.is_object())
        {
            if let Some(track) = parse_single_track(flac_audio, true, false) {
                tracks.push(track);
            }
        }

        if let Some(dolby_arr) = dash_obj
            .get("dolby")
            .and_then(|d| d.get("audio"))
            .and_then(|a| a.as_array())
        {
            for item in dolby_arr {
                if let Some(track) = parse_single_track(item, false, true) {
                    tracks.push(track);
                }
            }
        }
    }

    if tracks.is_empty() {
        let label = if bvid.is_empty() { "该视频" } else { bvid };
        return Err(anyhow!(
            "{label} 没有可用音轨（可能需要大会员、已下架或存在地区限制）"
        ));
    }

    // 码率优先降序，码率相同按档位ID降序，确保默认选到最高可用音质
    tracks.sort_by(|a, b| b.bandwidth.cmp(&a.bandwidth).then_with(|| b.id.cmp(&a.id)));
    Ok(tracks)
}

/// 按期望档位挑出最合适的音轨；期望档位不可用时退回码率最高档，避免播放失败。
pub fn pick_audio_track(
    tracks: &[AudioTrack],
    preferred_quality: Option<i32>,
) -> Option<&AudioTrack> {
    if tracks.is_empty() {
        return None;
    }
    if let Some(qid) = preferred_quality {
        if let Some(matched) = tracks.iter().find(|t| t.id == qid) {
            return Some(matched);
        }
    }
    tracks
        .iter()
        .max_by(|a, b| a.bandwidth.cmp(&b.bandwidth).then_with(|| a.id.cmp(&b.id)))
}

/// 解析 `/x/web-interface/nav` 响应，仅将 `-101` 或成功响应中的 `isLogin=false` 视作未登录。
///
/// # Errors
/// 业务码异常、登录标志缺失或已登录却缺少有效账号标识时返回错误，避免误判会话失效或覆盖原账号。
pub fn parse_nav(root: &Value) -> Result<UserInfo> {
    let data = &root["data"];
    let is_login = match root.get("code").and_then(Value::as_i64) {
        Some(-101) => false,
        Some(0) => data
            .get("isLogin")
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow!("账号状态响应缺少有效的登录标志"))?,
        // 账号接口的错误消息可能包含请求信息，不将原文传递给调用方。
        _ => return Err(anyhow!("账号状态接口返回异常，请稍后重试")),
    };
    if !is_login {
        return Ok(UserInfo {
            is_login: false,
            uname: String::new(),
            mid: 0,
            avatar: String::new(),
        });
    }

    let mid = data
        .get("mid")
        .and_then(Value::as_i64)
        .filter(|&mid| mid > 0)
        .ok_or_else(|| anyhow!("账号状态响应缺少有效的账号标识"))?;
    let uname = data
        .get("uname")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let avatar = data
        .get("face")
        .and_then(Value::as_str)
        .map(upgrade_https_url)
        .unwrap_or_default();

    Ok(UserInfo {
        is_login: true,
        uname,
        mid,
        avatar,
    })
}

/// 解析 `/x/v3/fav/folder/created/list-all` 响应，容忍未登录时的 `data: null`。
///
/// # Errors
/// 接口业务码非0时返回错误。
pub fn parse_fav_folders(root: &Value) -> Result<Vec<FavFolder>> {
    check_api_code(root, "获取收藏夹列表")?;

    let mut list = Vec::new();
    if let Some(arr) = root
        .get("data")
        .and_then(|d| d.get("list"))
        .and_then(|l| l.as_array())
    {
        for f in arr {
            let id = f.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            if id <= 0 {
                continue;
            }
            let title = f
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let media_count = f.get("media_count").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let attr = f.get("attr").and_then(|v| v.as_i64()).unwrap_or(0);
            list.push(FavFolder {
                id,
                title,
                media_count: media_count.max(0),
                is_private: (attr & PRIVATE_FOLDER_ATTR_BIT) != 0,
            });
        }
    }
    Ok(list)
}

/// 解析 `/x/v3/fav/resource/list` 响应，仅保留有效可播视频条目并返回翻页信息。
///
/// # Errors
/// 接口业务码非0时返回错误。
pub fn parse_fav_resources(root: &Value) -> Result<FavPage> {
    check_api_code(root, "获取收藏夹内容")?;

    let data = root.get("data").unwrap_or(&Value::Null);
    let info = data.get("info");
    let media_id = info
        .and_then(|i| i.get("id"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let media_count = info
        .and_then(|i| i.get("media_count"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0) as i32;
    let has_more = data
        .get("has_more")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut videos = Vec::new();
    if let Some(medias) = data.get("medias").and_then(|m| m.as_array()) {
        for item in medias {
            let item_type = item
                .get("type")
                .and_then(|v| v.as_i64())
                .unwrap_or(FAV_ITEM_TYPE_VIDEO);
            let attr = item
                .get("attr")
                .and_then(|v| v.as_i64())
                .unwrap_or(FAV_ITEM_OK_ATTR);
            // 失效条目或非视频稿件无法请求 playurl，提前过滤免得点击报错
            if item_type != FAV_ITEM_TYPE_VIDEO || attr != FAV_ITEM_OK_ATTR {
                continue;
            }

            let bvid = item
                .get("bvid")
                .or_else(|| item.get("bv_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if bvid.is_empty() {
                continue;
            }

            let aid = item.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let raw_title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let pic = item
                .get("cover")
                .and_then(|v| v.as_str())
                .map(upgrade_https_url)
                .unwrap_or_default();

            let upper = item.get("upper");
            let owner_name = upper
                .and_then(|u| u.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let owner_mid = upper
                .and_then(|u| u.get("mid"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let duration = parse_duration_value(item.get("duration"));

            videos.push(Video {
                bvid: bvid.to_string(),
                aid,
                title: clean_html_tags(raw_title),
                pic,
                owner_name,
                owner_mid,
                duration,
                pages: Vec::new(),
            });
        }
    }

    Ok(FavPage {
        videos,
        media_id,
        media_count: media_count.max(0),
        has_more,
    })
}

#[cfg(test)]
mod tests {
    //! 使用离线手写JSON样本验证B站全量接口纯解析函数，绝不发起网络请求。

    use serde_json::json;

    use super::{
        parse_audio_tracks, parse_duration_str, parse_fav_folders, parse_fav_resources, parse_nav,
        parse_search_response, parse_video_detail, pick_audio_track,
    };

    /// 分秒、时分秒、纯秒与非法格式必须稳定转换。
    #[test]
    fn parses_various_duration_shapes() {
        assert_eq!(parse_duration_str("04:32"), 272);
        assert_eq!(parse_duration_str("1:02:03"), 3723);
        assert_eq!(parse_duration_str("185"), 185);
        assert_eq!(parse_duration_str(""), 0);
        assert_eq!(parse_duration_str("1:2:3:4"), 0);
        assert_eq!(parse_duration_str("invalid:15"), 15);
    }

    /// 搜索解析应过滤非视频条目、清洗高亮标签并升级封面链接。
    #[test]
    fn parses_search_response_and_filters_non_videos() {
        let payload = json!({
            "code": 0,
            "data": {
                "page": 2,
                "numPages": 5,
                "numResults": 120,
                "result": [
                    {
                        "type": "video",
                        "bvid": "BV1music001",
                        "aid": 1001,
                        "title": "<em class=\"keyword\">晴天</em> - 现场版",
                        "author": "音乐<em>搬运</em>",
                        "mid": 88,
                        "pic": "//i0.hdslb.com/cover.jpg",
                        "duration": "04:29"
                    },
                    {
                        "type": "media_bangumi",
                        "bvid": "BV1skipme",
                        "title": "番剧条目"
                    },
                    {
                        "type": "video",
                        "bvid": "",
                        "title": "缺bvid脏数据"
                    }
                ]
            }
        });

        let res = parse_search_response(&payload, 1).unwrap();
        assert_eq!(res.page, 2);
        assert_eq!(res.total_pages, 5);
        assert_eq!(res.total, 120);
        assert_eq!(res.videos.len(), 1);
        assert_eq!(res.videos[0].title, "晴天 - 现场版");
        assert_eq!(res.videos[0].owner_name, "音乐搬运");
        assert_eq!(res.videos[0].pic, "https://i0.hdslb.com/cover.jpg");
        assert_eq!(res.videos[0].duration, 269);
    }

    /// 多P视频详情必须保留每个分P各自的cid和时长，且视频级cid兜底有效。
    #[test]
    fn parses_multipart_video_detail_and_single_page_fallback() {
        let multi = json!({
            "code": 0,
            "data": {
                "bvid": "BV1multi",
                "aid": 9,
                "title": "专辑合集",
                "pic": "http://i1.hdslb.com/a.jpg",
                "duration": 500,
                "owner": { "name": "UP主", "mid": 77 },
                "pages": [
                    { "cid": 101, "page": 1, "part": "第一首", "duration": 200 },
                    { "cid": 0, "page": 2, "part": "无cid脏数据", "duration": 100 },
                    { "cid": 102, "page": 2, "part": "", "duration": 300 }
                ]
            }
        });
        let v = parse_video_detail(&multi, "BV1fallback").unwrap();
        assert_eq!(v.pic, "https://i1.hdslb.com/a.jpg");
        assert_eq!(v.pages.len(), 2);
        assert_eq!(v.pages[0].cid, 101);
        assert_eq!(v.pages[0].duration, 200);
        assert_eq!(v.pages[1].cid, 102);
        assert_eq!(v.pages[1].part, "第 2 P");
        assert_eq!(v.pages[1].duration, 300);

        let fallback = json!({
            "code": 0,
            "data": {
                "aid": 10,
                "cid": 555,
                "title": "单P无pages数组",
                "duration": 123,
                "owner": { "name": "作者", "mid": 1 }
            }
        });
        let v2 = parse_video_detail(&fallback, "BV1fb").unwrap();
        assert_eq!(v2.bvid, "BV1fb");
        assert_eq!(v2.pages.len(), 1);
        assert_eq!(v2.pages[0].cid, 555);
        assert_eq!(v2.pages[0].duration, 123);
    }

    /// 音轨解析必须同时兼容常规audio、flac无损、dolby以及backupUrl回退。
    #[test]
    fn parses_dash_audio_flac_dolby_and_backup_urls() {
        let payload = json!({
            "code": 0,
            "data": {
                "dash": {
                    "audio": [
                        {
                            "id": 30216,
                            "bandwidth": 65000,
                            "codecs": "mp4a.40.2",
                            "baseUrl": "https://cdn.example/64k.m4s",
                            "backupUrl": ["https://bak.example/64k.m4s"]
                        },
                        {
                            "id": 30280,
                            "bandwidth": 192000,
                            "codecs": "mp4a.40.2",
                            "base_url": "",
                            "backup_url": ["https://bak.example/192k.m4s", "https://bak2.example/192k.m4s"]
                        }
                    ],
                    "flac": {
                        "audio": {
                            "id": 30251,
                            "bandwidth": 0,
                            "codecs": "fLaC",
                            "baseUrl": "https://cdn.example/hires.m4s"
                        }
                    },
                    "dolby": {
                        "audio": [
                            {
                                "id": 30250,
                                "bandwidth": 256000,
                                "codecs": "ec-3",
                                "baseUrl": "https://cdn.example/dolby.m4s"
                            }
                        ]
                    }
                }
            }
        });

        let tracks = parse_audio_tracks(&payload, "BV1hi").unwrap();
        assert_eq!(tracks.len(), 4);
        assert_eq!(tracks[0].id, 30251);
        assert!(tracks[0].is_lossless);
        assert_eq!(tracks[0].bandwidth, 1_000_000);
        assert_eq!(tracks[1].id, 30250);
        assert!(tracks[1].is_dolby);
        assert_eq!(tracks[2].id, 30280);
        assert_eq!(tracks[2].base_url, "https://bak.example/192k.m4s");
        assert_eq!(tracks[2].backup_urls, vec!["https://bak2.example/192k.m4s"]);

        let picked = pick_audio_track(&tracks, Some(30216)).unwrap();
        assert_eq!(picked.id, 30216);
        let fallback_best = pick_audio_track(&tracks, Some(99999)).unwrap();
        assert_eq!(fallback_best.id, 30251);
    }

    /// 没有任何音轨时必须报错，不能静默返回空列表。
    #[test]
    fn errors_when_no_audio_tracks_exist() {
        let payload = json!({ "code": 0, "data": { "dash": { "audio": [] } } });
        assert!(parse_audio_tracks(&payload, "BV1empty").is_err());
    }

    /// nav接口在code=-101时应返回未登录而非错误，已登录时正确提取资料。
    #[test]
    fn parses_nav_logged_out_and_logged_in() {
        let logged_out = json!({ "code": -101, "message": "账号未登录" });
        let u0 = parse_nav(&logged_out).unwrap();
        assert!(!u0.is_login);
        assert_eq!(u0.mid, 0);

        let logged_in = json!({
            "code": 0,
            "data": {
                "isLogin": true,
                "uname": "测试乐迷",
                "mid": 42,
                "face": "//i0.hdslb.com/face.jpg"
            }
        });
        let u1 = parse_nav(&logged_in).unwrap();
        assert!(u1.is_login);
        assert_eq!(u1.uname, "测试乐迷");
        assert_eq!(u1.mid, 42);
        assert_eq!(u1.avatar, "https://i0.hdslb.com/face.jpg");
    }

    /// 明确未登录时忽略附带资料，已登录时允许昵称和头像暂时缺失。
    #[test]
    fn nav_distinguishes_login_from_optional_profile_fields() {
        let guest = parse_nav(&json!({
            "code": 0, "data": { "isLogin": false, "mid": 42, "uname": "历史昵称" }
        }))
        .unwrap();
        assert!(!guest.is_login);
        assert_eq!(guest.mid, 0);
        assert!(guest.uname.is_empty());

        let user =
            parse_nav(&json!({ "code": 0, "data": { "isLogin": true, "mid": 42 } })).unwrap();
        assert!(user.is_login);
        assert_eq!(user.mid, 42);
    }

    /// 接口异常或响应结构变化不应被误判为会话过期，也不能将服务端消息带入错误提示。
    #[test]
    fn nav_rejects_uncertain_status_without_echoing_messages() {
        for payload in [
            json!({ "data": { "isLogin": false } }),
            json!({ "code": "0", "data": { "isLogin": false } }),
            json!({ "code": -412, "message": "服务端原文", "data": { "isLogin": false } }),
            json!({ "code": 0 }),
            json!({ "code": 0, "data": null }),
            json!({ "code": 0, "data": {} }),
            json!({ "code": 0, "data": { "isLogin": "false" } }),
        ] {
            let error = parse_nav(&payload).unwrap_err();
            assert!(!error.to_string().contains("服务端原文"));
        }
    }

    /// 只有正整数账号标识才能确认新会话归属，避免无效登录覆盖现有会话。
    #[test]
    fn nav_rejects_login_without_positive_mid() {
        for data in [
            json!({ "isLogin": true }),
            json!({ "isLogin": true, "mid": 0 }),
            json!({ "isLogin": true, "mid": -1 }),
            json!({ "isLogin": true, "mid": "42" }),
        ] {
            assert!(parse_nav(&json!({ "code": 0, "data": data })).is_err());
        }
    }

    /// 收藏夹列表与内容必须容忍data=null，识别私密位并过滤失效条目。
    #[test]
    fn parses_fav_folders_and_resources_with_edge_cases() {
        let null_folders = json!({ "code": 0, "data": null });
        assert!(parse_fav_folders(&null_folders).unwrap().is_empty());

        let folders_json = json!({
            "code": 0,
            "data": {
                "list": [
                    { "id": 100, "title": "公开歌单", "media_count": 12, "attr": 0 },
                    { "id": 101, "title": "私密歌单", "media_count": 5, "attr": 22 },
                    { "id": 0, "title": "非法零id", "media_count": 1, "attr": 0 }
                ]
            }
        });
        let folders = parse_fav_folders(&folders_json).unwrap();
        assert_eq!(folders.len(), 2);
        assert!(!folders[0].is_private);
        assert!(folders[1].is_private);

        let resources_json = json!({
            "code": 0,
            "data": {
                "info": { "id": 100, "media_count": 25 },
                "has_more": true,
                "medias": [
                    {
                        "id": 1,
                        "bv_id": "BV1ok",
                        "type": 2,
                        "attr": 0,
                        "title": "有效曲目",
                        "cover": "http://i0.hdslb.com/c.jpg",
                        "duration": 210,
                        "upper": { "name": "歌手", "mid": 9 }
                    },
                    {
                        "id": 2,
                        "bvid": "BV1dead",
                        "type": 2,
                        "attr": 9,
                        "title": "已失效视频"
                    },
                    {
                        "id": 3,
                        "bvid": "BV1audio",
                        "type": 12,
                        "attr": 0,
                        "title": "非视频条目"
                    }
                ]
            }
        });
        let page = parse_fav_resources(&resources_json).unwrap();
        assert!(page.has_more);
        assert_eq!(page.media_count, 25);
        assert_eq!(page.videos.len(), 1);
        assert_eq!(page.videos[0].bvid, "BV1ok");
        assert_eq!(page.videos[0].pic, "https://i0.hdslb.com/c.jpg");
    }
}
