//! 封装B站只读接口请求并复用纯解析模块，HTTP会话与限速统一交给BiliClient。

use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

use crate::client::BiliClient;
use crate::models::{AudioTrack, FavFolder, FavPage, SearchResult, UserInfo, Video};
use crate::parser::{
    parse_audio_tracks, parse_fav_folders, parse_fav_resources, parse_nav, parse_search_response,
    parse_video_detail,
};

/// B站Web接口默认根地址。
const DEFAULT_API_BASE: &str = "https://api.bilibili.com";

/// 复用HTTP客户端与详情内存缓存的B站只读接口入口。
#[derive(Clone)]
pub struct BiliApi {
    client: BiliClient,
    api_base: String,
    /// 缓存已补全分P的详情，避免多P切歌反复打 `/view` 触发风控。
    video_cache: Arc<Mutex<HashMap<String, Video>>>,
}

impl BiliApi {
    /// 注入共享客户端并指向生产接口域名。
    pub fn new(client: BiliClient) -> Self {
        Self::with_base_url(client, DEFAULT_API_BASE)
    }

    /// 使用自定义接口根地址构造实例（供集成测试指向本地Mock服务）。
    pub fn with_base_url(client: BiliClient, api_base: impl Into<String>) -> Self {
        Self {
            client,
            api_base: api_base.into().trim_end_matches('/').to_string(),
            video_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// 按关键词搜索视频；空关键词不发请求，直接返回空页避免消耗风控额度。
    ///
    /// # Errors
    /// 网络请求失败、响应JSON损坏或业务错误码非0时返回错误。
    pub async fn search(&self, keyword: &str, page: i32) -> Result<SearchResult> {
        let trimmed = keyword.trim();
        let safe_page = page.max(1);
        if trimmed.is_empty() {
            return Ok(SearchResult {
                videos: Vec::new(),
                page: safe_page,
                total_pages: 1,
                total: 0,
            });
        }

        let encoded_kw = urlencoding::encode(trimmed);
        let url = format!(
            "{}/x/web-interface/search/type?search_type=video&keyword={}&page={}&page_size=30",
            self.api_base, encoded_kw, safe_page
        );

        let root: Value = self.client.get_json(&url).await?;
        parse_search_response(&root, safe_page)
    }

    /// 获取视频详情及完整分P列表（`/x/web-interface/view`），命中内存缓存时免网络请求。
    ///
    /// # Errors
    /// 网络请求失败、响应缺少 `data` 或业务错误码非0时返回错误。
    pub async fn get_video_detail(&self, bvid: &str) -> Result<Video> {
        if let Some(hit) = self.video_cache.lock().await.get(bvid).cloned() {
            return Ok(hit);
        }

        let url = format!(
            "{}/x/web-interface/view?bvid={}",
            self.api_base,
            urlencoding::encode(bvid)
        );
        let root: Value = self.client.get_json(&url).await?;
        let video = parse_video_detail(&root, bvid)?;

        // 仅当拿到分P时写入详情缓存，避免空壳缓存遮蔽后续重查
        if !video.pages.is_empty() {
            self.video_cache
                .lock()
                .await
                .insert(video.bvid.clone(), video.clone());
        }
        Ok(video)
    }

    /// 获取音频DASH格式音轨列表（`/x/player/playurl`），返回按码率降序的音轨。
    ///
    /// 使用实测匿名与登录均稳定返回 `code=0` 的 `/x/player/playurl` 端点（`fnval=16`）。
    ///
    /// # Errors
    /// 网络请求失败、业务错误码非0或稿件无可用音轨时返回错误。
    pub async fn get_audio_tracks(&self, bvid: &str, cid: i64) -> Result<Vec<AudioTrack>> {
        let url = format!(
            "{}/x/player/playurl?bvid={}&cid={}&fnval=16",
            self.api_base,
            urlencoding::encode(bvid),
            cid
        );

        let root: Value = self.client.get_json(&url).await?;
        parse_audio_tracks(&root, bvid)
    }

    /// 获取当前登录用户信息（`/x/web-interface/nav`）。
    ///
    /// # Errors
    /// 网络请求失败或接口返回非0且非 `-101` 的错误码时返回错误。
    pub async fn get_user_info(&self) -> Result<UserInfo> {
        let url = format!("{}/x/web-interface/nav", self.api_base);
        let root: Value = self.client.get_json(&url).await?;
        parse_nav(&root)
    }

    /// 获取指定账号创建的收藏夹列表（`/x/v3/fav/folder/created/list-all`）。
    ///
    /// # Errors
    /// 网络请求失败或接口业务码非0时返回错误。
    pub async fn get_fav_folders(&self, mid: i64) -> Result<Vec<FavFolder>> {
        let url = format!(
            "{}/x/v3/fav/folder/created/list-all?up_mid={}",
            self.api_base, mid
        );
        let root: Value = self.client.get_json(&url).await?;
        parse_fav_folders(&root)
    }

    /// 获取指定收藏夹内的一页视频列表（`/x/v3/fav/resource/list`）。
    ///
    /// # Errors
    /// 网络请求失败或接口业务码非0时返回错误。
    pub async fn get_fav_resources(&self, media_id: i64, page: i32) -> Result<FavPage> {
        let url = format!(
            "{}/x/v3/fav/resource/list?media_id={}&pn={}&ps=20",
            self.api_base,
            media_id,
            page.max(1)
        );
        let root: Value = self.client.get_json(&url).await?;
        parse_fav_resources(&root)
    }
}
