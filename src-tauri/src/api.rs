//! 封装B站只读接口请求并复用纯解析模块，HTTP会话与限速统一交给BiliClient。

use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

use crate::client::BiliClient;
use crate::models::{AccountCheck, AudioTrack, FavFolder, FavPage, SearchResult, UserInfo, Video};
use crate::parser::{
    parse_audio_tracks, parse_fav_folders, parse_fav_resources, parse_nav, parse_search_response,
    parse_video_detail,
};
use crate::session::manual_cookie_header;

/// B站Web接口默认根地址。
const DEFAULT_API_BASE: &str = "https://api.bilibili.com";

/// 仅能由官网校验成功的候选会话构造，取消时直接丢弃，禁止序列化或打印凭据。
pub struct VerifiedLogin {
    /// 持久化目标与发起验证的客户端绑定，避免写入另一份会话。
    client: BiliClient,
    /// 经过验证的原始 Cookie，仅供一次提交使用。
    raw: String,
    /// 由同一次验证得到的公开账号资料。
    user: UserInfo,
}

impl VerifiedLogin {
    /// 消费验证结果并原子保存会话，只向调用方交还公开资料。
    ///
    /// # Errors
    /// 写入失败时返回错误，保留原来的账号和会话文件。
    pub async fn commit(self) -> Result<UserInfo> {
        self.client
            .set_cookie(self.raw, self.user.uname.clone(), self.user.mid)
            .await?;
        Ok(self.user)
    }

    /// 只读访问已验证的公开资料，不触发会话变更。
    pub fn user(&self) -> &UserInfo {
        &self.user
    }
}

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

    /// 无本地凭据时直接报告未登录，已有会话时只读检查，不因断网或过期改写会话。
    ///
    /// # Errors
    /// 接口异常或响应无法确认登录状态时返回错误，调用方应保留上次的资料。
    pub async fn check_account(&self) -> Result<AccountCheck> {
        let has_session = self.client.has_cookie().await;
        let user = if has_session {
            self.get_user_info().await?
        } else {
            UserInfo {
                is_login: false,
                uname: String::new(),
                mid: 0,
                avatar: String::new(),
            }
        };
        Ok(AccountCheck { has_session, user })
    }

    /// 通过独立的候选会话验证手动导入的凭据，与正式请求共用预热、限速和接口地址。
    ///
    /// # Errors
    /// 缺少会话凭据、账号无效或接口不可用时返回错误，不传出服务器消息或凭据。
    pub async fn verify_login(&self, input: &str) -> Result<VerifiedLogin> {
        let raw = manual_cookie_header(input)
            .ok_or_else(|| anyhow::anyhow!("请粘贴包含有效 SESSDATA 的 B 站 Cookie"))?;
        let candidate = self.client.candidate_session(&raw)?;
        let user = Self::with_base_url(candidate, &self.api_base)
            .get_user_info()
            .await
            .map_err(|_| anyhow::anyhow!("验证账号状态失败，请检查网络后重试"))?;
        anyhow::ensure!(user.is_login, "登录凭据无效或已过期，请重新登录");
        Ok(VerifiedLogin {
            client: self.client.clone(),
            raw,
            user,
        })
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

#[cfg(test)]
mod tests {
    //! 使用回环接口和独立会话目录验证账号状态、候选凭据隔离与前端字段契约。

    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use super::BiliApi;
    use crate::client::{BiliClient, ClientConfig};
    use crate::models::AccountCheck;
    use crate::session::{format_cookie_header, SessionStore};

    /// 模拟本地已有账号的有效响应。
    const ACTIVE: &str = r#"{"code":0,"data":{"isLogin":true,"mid":17}}"#;
    /// 模拟接口明确确认凭据过期的响应。
    const EXPIRED: &str = r#"{"code":-101}"#;

    /// 由进程号和模拟账号标识生成临时占位符，避免在样本中保存凭据值。
    fn placeholder(mid: i64) -> String {
        format!("SESSDATA={}_{mid}", std::process::id())
    }

    /// 创建指向本机的接口和临时会话存储，预热请求也只能发往回环地址。
    async fn fixture() -> (BiliApi, TcpListener, SessionStore) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir()
            .join(format!("bilimusic_nav_{}_{stamp}", addr.port()))
            .join("session.json");
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(path.clone()),
            ClientConfig {
                warmup_url: format!("http://{addr}/warmup"),
                max_retries: 1,
                min_request_interval: Duration::ZERO,
                ..Default::default()
            },
        )
        .unwrap();
        (
            BiliApi::with_base_url(client, format!("http://{addr}")),
            listener,
            SessionStore::with_path(path),
        )
    }

    /// 先接收匿名预热，再按预期的账号标识逐个校验请求，仅返回预设的状态响应。
    async fn serve_nav(listener: TcpListener, responses: Vec<(i64, &'static str)>) {
        for (mid, body) in std::iter::once((0, "{}")).chain(responses) {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
            }
            let cookie = request
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case("cookie"));
            if mid == 0 {
                assert!(request.starts_with("GET /warmup ") && cookie.is_none());
            } else {
                assert!(request.starts_with("GET /x/web-interface/nav "));
                // 仅断言比较结果，避免失败时打印实际请求头。
                assert!(cookie.is_some_and(|(_, value)| value.trim() == placeholder(mid)));
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    }

    /// 检查前端契约只包含顶层公开字段，模拟样本仅在账号标识为正时表示已登录。
    fn assert_status(status: AccountCheck, has_session: bool, mid: i64) {
        let expected = json!({
            "hasSession": has_session, "isLogin": mid > 0, "mid": mid, "uname": "", "avatar": ""
        });
        assert!(json!(status) == expected, "账号状态字段或取值不符");
    }

    /// 无会话时直接返回前端需要的顶层字段，连主页预热也不触发。
    #[tokio::test]
    async fn check_account_without_session_skips_network() {
        let (api, listener, store) = fixture().await;
        let status = tokio::select! {
            _ = listener.accept() => panic!("无会话时不应发出请求"),
            result = api.check_account() => result.unwrap(),
        };
        assert_status(status, false, 0);
        assert!(!store.file_path().exists());
    }

    /// 区分有效、过期和异常响应，确认再次检测仍会使用原有会话。
    #[tokio::test]
    async fn check_account_distinguishes_expiry_from_errors_without_clearing_session() {
        let (api, listener, store) = fixture().await;
        api.client
            .set_cookie(placeholder(17), String::new(), 17)
            .await
            .unwrap();
        let server = tokio::spawn(serve_nav(
            listener,
            vec![(17, ACTIVE), (17, EXPIRED), (17, "{}"), (17, ACTIVE)],
        ));
        assert_status(api.check_account().await.unwrap(), true, 17);
        assert_status(api.check_account().await.unwrap(), true, 0);
        assert!(api.check_account().await.is_err());
        assert_eq!(api.check_account().await.unwrap().user.mid, 17);
        assert!(store
            .load()
            .is_some_and(|s| format_cookie_header(&s.cookies) == placeholder(17)));
        server.await.unwrap();
        api.client.clear_cookie().await.unwrap();
        std::fs::remove_dir(store.file_path().parent().unwrap()).unwrap();
    }

    /// 候选账号验证成功或失败都不能直接替换内存或磁盘上的原会话。
    #[tokio::test]
    async fn verify_login_keeps_previous_session_until_committed() {
        let (api, listener, store) = fixture().await;
        api.client
            .set_cookie(placeholder(17), String::new(), 17)
            .await
            .unwrap();
        let candidate = r#"{"code":0,"data":{"isLogin":true,"mid":28}}"#;
        let server = tokio::spawn(serve_nav(
            listener,
            vec![(28, candidate), (17, ACTIVE), (28, EXPIRED), (17, ACTIVE)],
        ));
        for valid in [true, false] {
            let result = api.verify_login(&placeholder(28)).await;
            if valid {
                assert_eq!(result.unwrap().user().mid, 28);
            } else {
                assert!(result.is_err());
            }
            assert_eq!(api.check_account().await.unwrap().user.mid, 17);
            assert!(store.load().is_some_and(
                |s| s.mid == 17 && format_cookie_header(&s.cookies) == placeholder(17)
            ));
        }
        server.await.unwrap();
        api.client.clear_cookie().await.unwrap();
        std::fs::remove_dir(store.file_path().parent().unwrap()).unwrap();
    }
}
