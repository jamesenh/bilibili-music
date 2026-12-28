//! 管理HTTP会话、预热等待、请求头、限速与412/429退避重试。
//!
//! 设计约束：
//! - 自动 Cookie 存储只接收匿名设备标记，登录凭据仅从显式会话读取，且不进入日志或错误消息；
//! - 接口客户端与音频媒体客户端分离，音频CDN请求绝不附带 `Origin` 头；
//! - 业务请求必须等待首次预热完成再发出，降低触发B站412风控的概率。

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use reqwest::cookie::{CookieStore, Jar};
use reqwest::header::{HeaderMap, HeaderValue, REFERER, USER_AGENT};
use reqwest::{StatusCode, Url};
use tokio::sync::Mutex;

use crate::diagnostics::{record, Event};
use crate::session::{format_cookie_header, parse_cookie_header, Session, SessionStore};

/// 模拟桌面浏览器的请求标识，用于B站接口与CDN请求。
pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
/// 延续防风控约束的800毫秒请求间隔，不为提速而调小。
pub const DEFAULT_MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(800);
/// 含首次尝试在内的最大请求次数。
pub const DEFAULT_MAX_RETRIES: usize = 3;
/// 指数退避基础时长。
pub const DEFAULT_BASE_BACKOFF: Duration = Duration::from_secs(1);
/// 默认预热主页地址，用于下发匿名 `buvid3` / `b_nut`。
pub const DEFAULT_WARMUP_URL: &str = "https://www.bilibili.com/";

/// 让候选会话与正式会话共享匿名预热结果，防止响应头在验证失败或登出后恢复登录。
#[derive(Default)]
struct AnonymousCookieStore {
    /// 域、路径和有效期仍由 reqwest 按原规则处理。
    jar: Jar,
}

impl CookieStore for AnonymousCookieStore {
    /// 仅放行明确的设备标记，不让未知的账号字段通过 Set-Cookie 进入共享存储。
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let mut anonymous = headers.filter(|header| {
            header
                .to_str()
                .ok()
                .and_then(|text| text.split_once('='))
                .is_some_and(|(name, _)| {
                    matches!(
                        name.trim(),
                        "buvid3" | "buvid4" | "b_nut" | "buvid_fp" | "b_lsid"
                    )
                })
        });
        self.jar.set_cookies(&mut anonymous, url);
    }

    /// 仅在请求未显式提供 Cookie 头时由 reqwest 取出匹配的匿名标记。
    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        self.jar.cookies(url)
    }
}

/// 客户端运行参数，生产路径使用防风控默认值，测试可注入本地地址与短退避。
#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub min_request_interval: Duration,
    pub max_retries: usize,
    pub base_backoff: Duration,
    pub timeout: Duration,
    pub warmup_url: String,
}

impl Default for ClientConfig {
    /// 构造带防风控参数的默认配置。
    fn default() -> Self {
        Self {
            min_request_interval: DEFAULT_MIN_REQUEST_INTERVAL,
            max_retries: DEFAULT_MAX_RETRIES,
            base_backoff: DEFAULT_BASE_BACKOFF,
            timeout: Duration::from_secs(15),
            warmup_url: DEFAULT_WARMUP_URL.to_string(),
        }
    }
}

/// 共享会话、Cookie、预热状态与限速器的异步HTTP客户端。
#[derive(Clone)]
pub struct BiliClient {
    api_client: reqwest::Client,
    media_client: reqwest::Client,
    last_request_time: Arc<Mutex<Option<Instant>>>,
    warmup_done: Arc<Mutex<bool>>,
    cookies: Arc<Mutex<Option<String>>>,
    session_store: Arc<SessionStore>,
    config: Arc<ClientConfig>,
}

/// 判断HTTP状态码是否属于可退避重试的瞬态风控或服务端故障。
pub fn is_retryable_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::PRECONDITION_FAILED
            | StatusCode::TOO_MANY_REQUESTS
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

/// 按尝试序号计算指数退避时长（base * 2^attempt）。
pub fn backoff_delay(base: Duration, attempt: usize) -> Duration {
    let shift = attempt.min(5) as u32;
    let factor = 1u32 << shift;
    base.saturating_mul(factor)
}

impl BiliClient {
    /// 使用默认系统会话路径和防风控配置创建客户端。
    ///
    /// # Errors
    /// 会话目录不可用或HTTP客户端构建失败时返回错误。
    pub fn new() -> Result<Self> {
        let session_store = SessionStore::new()?;
        Self::with_store_and_config(session_store, ClientConfig::default())
    }

    /// 使用注入的会话存储和运行配置创建客户端，隔离匿名设备标记与已验证的账号凭据。
    ///
    /// # Errors
    /// HTTP客户端构建失败时返回错误。
    pub fn with_store_and_config(
        session_store: SessionStore,
        config: ClientConfig,
    ) -> Result<Self> {
        let mut api_headers = HeaderMap::new();
        api_headers.insert(USER_AGENT, HeaderValue::from_static(DEFAULT_USER_AGENT));
        api_headers.insert(
            REFERER,
            HeaderValue::from_static("https://www.bilibili.com/"),
        );

        let api_client = reqwest::Client::builder()
            .default_headers(api_headers)
            .cookie_provider(Arc::new(AnonymousCookieStore::default()))
            .gzip(true)
            .timeout(config.timeout)
            .build()?;

        // 媒体流客户端只带 UA 与 Referer，不设 Origin，且禁用自动 gzip 解压避免音频流异常
        let mut media_headers = HeaderMap::new();
        media_headers.insert(USER_AGENT, HeaderValue::from_static(DEFAULT_USER_AGENT));
        media_headers.insert(
            REFERER,
            HeaderValue::from_static("https://www.bilibili.com/"),
        );

        let media_client = reqwest::Client::builder()
            .default_headers(media_headers)
            // 仍跟随 CDN 跳转，只关闭来源头的自动改写，避免上一跳的签名地址替换固定的 B 站 Referer。
            .referer(false)
            .cookie_store(false)
            .gzip(false)
            .connect_timeout(config.timeout)
            .build()?;

        let initial_cookies = session_store
            .load()
            .map(|s| format_cookie_header(&s.cookies));

        Ok(Self {
            api_client,
            media_client,
            last_request_time: Arc::new(Mutex::new(None)),
            warmup_done: Arc::new(Mutex::new(false)),
            cookies: Arc::new(Mutex::new(initial_cookies)),
            session_store: Arc::new(session_store),
            config: Arc::new(config),
        })
    }

    /// 限速器：确保两次接口请求间隔不低于配置下限（默认 800ms），防止触发 412/429。
    pub async fn rate_limit(&self) {
        if self.config.min_request_interval.is_zero() {
            return;
        }
        let mut last_time = self.last_request_time.lock().await;
        if let Some(t) = *last_time {
            let elapsed = t.elapsed();
            if elapsed < self.config.min_request_interval {
                tokio::time::sleep(self.config.min_request_interval - elapsed).await;
            }
        }
        *last_time = Some(Instant::now());
    }

    /// 执行主页预热，下发匿名 `buvid3` / `b_nut`；`force=false` 时并发调用会共享等待同一轮预热。
    ///
    /// # Errors
    /// 预热网络请求失败时返回错误；但首次预热仍会放行后续业务尝试，避免永久阻塞。
    pub async fn warm_up(&self, force: bool) -> Result<()> {
        let mut done = self.warmup_done.lock().await;
        if *done && !force {
            return Ok(());
        }

        self.rate_limit().await;
        let result = self.api_client.get(&self.config.warmup_url).send().await;
        // 即使预热失败也先标记已尝试，避免后续业务请求无限阻塞在预热锁上；
        // 若业务遇到 412/429，会通过 force=true 再次预热。
        *done = true;

        match result {
            Ok(resp) => {
                // 丢弃正文仅确保连接与Set-Cookie处理完毕
                let _ = resp.bytes().await;
                Ok(())
            }
            Err(e) => Err(anyhow!("会话预热失败: {e}")),
        }
    }

    /// 业务请求前的预热栅栏：确保首个接口请求发出前已完成首次预热尝试。
    async fn ensure_warmed_up(&self) {
        let _ = self.warm_up(false).await;
    }

    /// 生成只用于验证候选凭据的客户端，复用限速和预热状态，不改动当前会话或文件。
    /// 缺少登录凭据时提前返回错误。
    pub fn candidate_session(&self, raw: &str) -> Result<Self> {
        let cookies = parse_cookie_header(raw);
        if !cookies.contains_key("SESSDATA") {
            return Err(anyhow!("Cookie 中缺少有效的 SESSDATA 凭据"));
        }
        Ok(Self {
            cookies: Arc::new(Mutex::new(Some(format_cookie_header(&cookies)))),
            ..self.clone()
        })
    }

    /// 将通过校验的 Cookie 原文及对应昵称、账号标识保存为本地会话。
    ///
    /// # Errors
    /// Cookie中缺少 `SESSDATA` 或磁盘写入失败时返回错误。
    pub async fn set_cookie(&self, cookie_str: String, uname: String, mid: i64) -> Result<()> {
        let cookie_map = parse_cookie_header(&cookie_str);
        let session = Session {
            cookies: cookie_map,
            uname,
            mid,
            saved_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0),
        }
        .normalized();

        if !session.is_usable() {
            return Err(anyhow!("Cookie 中缺少有效的 SESSDATA 凭据"));
        }

        self.commit_session(Some(session)).await
    }

    /// 删除磁盘上的 `session.json`，删除失败时保留内存会话并报告错误。
    ///
    /// # Errors
    /// 磁盘会话文件因占用或权限不足无法删除时返回错误。
    pub async fn clear_cookie(&self) -> Result<()> {
        self.commit_session(None).await
    }

    /// 串行提交会话变更，传入空值表示登出。
    ///
    /// # Errors
    /// 文件操作失败或阻塞任务异常时返回中文提示，避免暴露底层错误中的敏感信息。
    async fn commit_session(&self, session: Option<Session>) -> Result<()> {
        let store = self.session_store.clone();
        // 在异步环境排队，再把锁交给阻塞任务。即使调用方停止等待，写盘与内存更新也不会被拆开。
        let mut current = self.cookies.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || {
            *current = match session {
                Some(session) => {
                    let header = format_cookie_header(&session.cookies);
                    store
                        .save(&session)
                        .map_err(|_| anyhow!("保存本地会话失败，请检查目录权限和磁盘空间"))?;
                    Some(header)
                }
                None => {
                    store
                        .clear()
                        .map_err(|_| anyhow!("删除本地会话失败，请检查文件占用和目录权限"))?;
                    None
                }
            };
            Ok(())
        })
        .await
        .map_err(|_| anyhow!("本地会话操作异常，请重试"))?
    }

    /// 获取会话文件完整路径，供前端明示凭据存储位置。
    pub fn session_file_path(&self) -> String {
        self.session_store.file_path().to_string_lossy().to_string()
    }

    /// 当前内存中是否挂载了登录凭据。
    pub async fn has_cookie(&self) -> bool {
        let c = self.cookies.lock().await;
        c.is_some()
    }

    /// 返回当前已挂载的Cookie头副本（仅内部构造请求使用，禁止记录日志）。
    async fn current_cookie_header(&self) -> Option<String> {
        self.cookies.lock().await.clone()
    }

    /// 发起带预热等待、限速和412/429/5xx指数退避重试的JSON GET请求。
    ///
    /// # Errors
    /// 不可重试HTTP错误（如403/404）、重试耗尽或响应JSON反序列化失败时返回错误。
    pub async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
        self.ensure_warmed_up().await;

        let max_attempts = self.config.max_retries.max(1);
        let mut last_err: Option<anyhow::Error> = None;

        for attempt in 0..max_attempts {
            if attempt > 0 {
                record(Event::Retry, attempt as i32);
            }
            self.rate_limit().await;

            let mut req = self.api_client.get(url);
            if let Some(cookie) = self.current_cookie_header().await {
                req = req.header("Cookie", cookie);
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    record(Event::ApiStatus, i32::from(status.as_u16()));
                    if status.is_success() {
                        let data = resp
                            .json::<T>()
                            .await
                            .map_err(|e| anyhow!("解析接口 JSON 响应失败: {e}"))?;
                        return Ok(data);
                    }

                    if !is_retryable_status(status) {
                        return Err(anyhow!("接口请求被拒绝 (HTTP {})", status.as_u16()));
                    }

                    last_err = Some(anyhow!("接口返回可重试状态码 (HTTP {})", status.as_u16()));
                    if attempt + 1 < max_attempts {
                        // 命中412/429风控时先强制重跑主页预热刷新匿名Cookie
                        if matches!(
                            status,
                            StatusCode::PRECONDITION_FAILED | StatusCode::TOO_MANY_REQUESTS
                        ) {
                            let _ = self.warm_up(true).await;
                        }
                        tokio::time::sleep(backoff_delay(self.config.base_backoff, attempt)).await;
                    }
                }
                Err(e) => {
                    record(Event::NetworkFailed, 0);
                    last_err = Some(anyhow!("网络请求异常: {}", e.without_url()));
                    if attempt + 1 < max_attempts {
                        tokio::time::sleep(backoff_delay(self.config.base_backoff, attempt)).await;
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow!("请求失败，已达到最大重试次数")))
    }

    /// 发起音频CDN流式下载请求，附带防盗链 `Referer` 且不附带 `Origin`，支持412/429/5xx退避重试。
    ///
    /// # Errors
    /// 不可重试状态码（如403签名过期）或重试耗尽时返回错误。
    pub async fn open_media_stream(&self, url: &str) -> Result<reqwest::Response> {
        let max_attempts = self.config.max_retries.max(1);
        let mut last_err: Option<anyhow::Error> = None;

        for attempt in 0..max_attempts {
            if attempt > 0 {
                record(Event::Retry, attempt as i32);
            }
            // 签名地址已授权下载，主备CDN都不能收到账号或上次响应设置的Cookie。
            let req = self.media_client.get(url);

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    record(Event::MediaStatus, i32::from(status.as_u16()));
                    if status.is_success() {
                        return Ok(resp);
                    }
                    if !is_retryable_status(status) {
                        return Err(anyhow!("音频 CDN 拒绝访问 (HTTP {})", status.as_u16()));
                    }
                    last_err = Some(anyhow!("音频 CDN 暂不可用 (HTTP {})", status.as_u16()));
                    if attempt + 1 < max_attempts {
                        tokio::time::sleep(backoff_delay(self.config.base_backoff, attempt)).await;
                    }
                }
                Err(e) => {
                    record(Event::NetworkFailed, 0);
                    last_err = Some(anyhow!("音频流连接失败: {}", e.without_url()));
                    if attempt + 1 < max_attempts {
                        tokio::time::sleep(backoff_delay(self.config.base_backoff, attempt)).await;
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow!("音频下载失败，已达到最大重试次数")))
    }
}

#[cfg(test)]
mod tests {
    //! 使用本地回环Mock HTTP服务验证预热等待、412重试、403不重试和Referer防盗链头。

    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::{BiliClient, ClientConfig};
    use crate::session::SessionStore;

    /// 生成位于系统临时目录下的唯一测试会话路径，避免触碰用户真实目录。
    fn temp_session_path(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "bilimusic_client_test_{label}_{}_{nanos}",
                std::process::id()
            ))
            .join("session.json")
    }

    /// 业务请求必须等待首次预热完成，且遇到412时触发二次预热并退避重试成功。
    #[tokio::test]
    async fn waits_for_warmup_and_retries_on_412() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let warmup_hits = Arc::new(AtomicUsize::new(0));
        let api_hits = Arc::new(AtomicUsize::new(0));
        let wh = warmup_hits.clone();
        let ah = api_hits.clone();

        let server = tokio::spawn(async move {
            // 预期：1次首次预热 + 1次412 + 1次重预热 + 1次成功 = 4个请求
            for _ in 0..4 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap();
                let req_text = String::from_utf8_lossy(&buf[..n]);
                let first_line = req_text.lines().next().unwrap_or("");

                let response = if first_line.starts_with("GET /warmup ") {
                    wh.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    "HTTP/1.1 200 OK\r\nSet-Cookie: buvid3=mockbuvid; Path=/\r\nContent-Length: 2\r\n\r\nok"
                } else if first_line.starts_with("GET /api ") {
                    assert!(req_text.to_lowercase().contains("cookie: probe=local"));
                    // 业务请求到达时首次预热必须已经完成
                    assert!(
                        wh.load(Ordering::SeqCst) >= 1,
                        "首次预热尚未完成即发出业务请求"
                    );
                    assert!(req_text
                        .to_lowercase()
                        .contains("referer: https://www.bilibili.com/"));
                    let hit = ah.fetch_add(1, Ordering::SeqCst);
                    if hit == 0 {
                        "HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\n\r\n"
                    } else {
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 10\r\n\r\n{\"code\":0}"
                    }
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"
                };

                socket.write_all(response.as_bytes()).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });

        let session_path = temp_session_path("retry412");
        let store = SessionStore::with_path(session_path.clone());
        let client = BiliClient::with_store_and_config(
            store,
            ClientConfig {
                min_request_interval: Duration::from_millis(0),
                max_retries: 3,
                base_backoff: Duration::from_millis(10),
                timeout: Duration::from_secs(5),
                warmup_url: format!("http://{addr}/warmup"),
            },
        )
        .unwrap();

        // 与CDN测试成对验证，业务接口仍能收到本机设置的会话标记。
        *client.cookies.lock().await = Some("probe=local".into());
        let val: Value = client
            .get_json(&format!("http://{addr}/api"))
            .await
            .unwrap();
        assert_eq!(val["code"], 0);
        assert_eq!(warmup_hits.load(Ordering::SeqCst), 2);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);

        server.await.unwrap();
        if let Some(parent) = session_path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    /// 回环验证候选登录、公开收藏夹分页和原会话隔离，不使用或保存真实凭据。
    #[tokio::test]
    async fn validates_candidate_without_overwriting_session() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let path = temp_session_path("candidate");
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
        assert!(client.candidate_session("probe=local").is_err());
        // 使用运行时生成的临时占位符，不在样本、断言或日志中留存凭据。
        let candidate = client
            .candidate_session(&format!("SESSDATA={}", std::process::id()))
            .unwrap();
        let server = tokio::spawn(async move {
            for (route, body) in [
                ("/warmup", "{}"),
                (
                    "/x/web-interface/nav",
                    r#"{"code":0,"data":{"isLogin":true,"mid":17}}"#,
                ),
                (
                    "/x/v3/fav/folder/created/list-all?up_mid=17",
                    r#"{"code":0,"data":{"list":[{"id":27,"media_count":1}]}}"#,
                ),
                (
                    "/x/v3/fav/resource/list?media_id=27&pn=1&ps=20",
                    r#"{"code":0,"data":{"info":{"id":27},"medias":[{"bvid":"BVdemo"}]}}"#,
                ),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 2048];
                let n = socket.read(&mut buf).await.unwrap();
                let text = String::from_utf8_lossy(&buf[..n]);
                assert!(text.starts_with(&format!("GET {route} ")));
                if route != "/warmup" {
                    assert!(text.to_lowercase().contains("cookie: sessdata="));
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let api = crate::api::BiliApi::with_base_url(candidate, format!("http://{addr}"));
        let user = api.get_user_info().await.unwrap();
        assert!(user.is_login);
        let folders = api.get_fav_folders(user.mid).await.unwrap();
        let page = api.get_fav_resources(folders[0].id, 1).await.unwrap();
        assert_eq!(page.videos.len(), 1);
        assert!(!client.has_cookie().await);
        assert!(!path.exists());
        server.await.unwrap();
    }

    /// 候选验证失败和正式登出后，匿名请求都只能携带预热设备标记。
    #[tokio::test]
    async fn response_cookies_cannot_restore_a_rejected_or_cleared_session() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let path = temp_session_path("anonymous");
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(path.clone()),
            ClientConfig {
                warmup_url: format!("http://{addr}/warmup"),
                min_request_interval: Duration::ZERO,
                max_retries: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let server = tokio::spawn(async move {
            for route in [
                "/warmup",
                "/x/web-interface/nav",
                "/guest",
                "/active",
                "/logout",
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 2048];
                let n = socket.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]);
                assert!(request.starts_with(&format!("GET {route} ")));
                // 只比较字段名，断言失败时也不能输出请求原文。
                let mut names: Vec<_> = request
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .filter(|(name, _)| name.eq_ignore_ascii_case("Cookie"))
                    .flat_map(|(_, value)| value.split(';'))
                    .filter_map(|pair| pair.split_once('=').map(|(name, _)| name.trim()))
                    .collect();
                names.sort_unstable();
                match route {
                    "/warmup" => assert!(names.is_empty()),
                    "/x/web-interface/nav" | "/active" => assert_eq!(names, ["SESSDATA"]),
                    _ => assert_eq!(names, ["b_nut", "buvid3", "buvid4"]),
                }

                let fields: &[&str] = if route == "/warmup" {
                    &["buvid3", "buvid4", "b_nut"]
                } else {
                    &[
                        "SESSDATA",
                        "bili_jct",
                        "DedeUserID",
                        "unknown_account_field",
                    ]
                };
                let mut headers = String::new();
                for field in fields {
                    headers.push_str(&format!(
                        "Set-Cookie: {field}={}; Path=/\r\n",
                        std::process::id()
                    ));
                }
                let body = if route == "/x/web-interface/nav" {
                    r#"{"code":-101}"#
                } else {
                    "{}"
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });

        let raw = format!("SESSDATA={}", std::process::id());
        let candidate = client.candidate_session(&raw).unwrap();
        let api = crate::api::BiliApi::with_base_url(candidate, format!("http://{addr}"));
        assert!(!api.get_user_info().await.unwrap().is_login);
        assert!(!client.has_cookie().await);
        client
            .get_json::<Value>(&format!("http://{addr}/guest"))
            .await
            .unwrap();

        client.set_cookie(raw, String::new(), 42).await.unwrap();
        assert!(path.is_file());
        client
            .get_json::<Value>(&format!("http://{addr}/active"))
            .await
            .unwrap();
        client.clear_cookie().await.unwrap();
        assert!(!client.has_cookie().await);
        assert!(!path.exists());
        client
            .get_json::<Value>(&format!("http://{addr}/logout"))
            .await
            .unwrap();
        server.await.unwrap();
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }

    /// 用同名目录模拟写入和删除失败，确保内存会话不会先于磁盘变更。
    #[tokio::test]
    async fn failed_session_writes_and_deletions_preserve_active_cookie() {
        let path = temp_session_path("commit_error");
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(path.clone()),
            ClientConfig::default(),
        )
        .unwrap();
        let raw = format!("SESSDATA={}", std::process::id());
        client
            .set_cookie(raw.clone(), String::new(), 42)
            .await
            .unwrap();
        let part = path.with_file_name("session.json.part");
        std::fs::create_dir(&part).unwrap();
        let replacement = format!("SESSDATA={}", u64::from(std::process::id()) + 1);
        assert!(client
            .set_cookie(replacement, String::new(), 43)
            .await
            .is_err());
        assert!(client.current_cookie_header().await.as_ref() == Some(&raw));
        assert_eq!(client.session_store.load().unwrap().mid, 42);
        std::fs::remove_dir(part).unwrap();

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(client.clear_cookie().await.is_err());
        assert!(client.current_cookie_header().await.as_ref() == Some(&raw));
        std::fs::remove_dir(&path).unwrap();
        client.clear_cookie().await.unwrap();
        assert!(!client.has_cookie().await);
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }

    /// 不可重试状态码（403）必须立刻失败，不得白耗重试次数，且媒体流不带Origin头。
    #[tokio::test]
    async fn does_not_retry_403_and_media_omits_origin() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let media_hits = Arc::new(AtomicUsize::new(0));
        let mh = media_hits.clone();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).to_lowercase();
            mh.fetch_add(1, Ordering::SeqCst);
            assert!(req_text.contains("referer: https://www.bilibili.com/"));
            assert!(!req_text.contains("\r\norigin:"));
            assert!(!req_text.contains("\r\ncookie:"));
            socket
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            socket.shutdown().await.unwrap();
        });

        let session_path = temp_session_path("no403");
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(session_path.clone()),
            ClientConfig {
                min_request_interval: Duration::from_millis(0),
                max_retries: 3,
                base_backoff: Duration::from_millis(5),
                timeout: Duration::from_secs(5),
                warmup_url: format!("http://{addr}/warmup"),
            },
        )
        .unwrap();

        // 只注入无凭据的测试标记，验证存在会话时也绝不转发。
        *client.cookies.lock().await = Some("probe=local".into());
        let err = client
            .open_media_stream(&format!("http://{addr}/audio.m4s"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("403"));
        assert_eq!(media_hits.load(Ordering::SeqCst), 1);

        server.await.unwrap();
        if let Some(parent) = session_path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}
