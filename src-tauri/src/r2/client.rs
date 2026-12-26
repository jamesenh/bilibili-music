//! 通过独立的 HTTP 客户端访问私有 R2 桶，负责签名、分页、条件写入和按范围读取。

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use reqwest::header::{HeaderValue, AUTHORIZATION, CONTENT_RANGE, ETAG};
use reqwest::{Body, Client, Method, RequestBuilder, Response, StatusCode};
use time::OffsetDateTime;

use super::parser::parse_page;
pub(super) use super::parser::Object;
use super::sign::{list_path, object_path, Signer};
use super::R2Config;

/// 一页最多 1000 个键，每键最多 1024 字节，额外预留 URL 编码和 XML 元数据空间。
const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
/// 防止超大桶或异常游标让单次刷新占用无界内存或持续产生请求。
const MAX_OBJECTS: usize = 100_000;
/// 即使服务端连续返回空页，也应有终止条件。
const MAX_PAGES: usize = 256;
/// 单个播放请求的上限为 2 MiB，长曲目由播放器分段读取。
const MAX_RANGE_BYTES: u64 = 2 * 1024 * 1024;

/// 一次云盘连接仅服务一个桶和一个目录，不共享 B 站的会话或请求头。
pub(super) struct R2Client {
    /// 独立连接池，禁止自动跳转和解压以保护签名和音频字节位置。
    http: Client,
    /// 生产环境仅接受当前账号的 Cloudflare HTTPS 入口。
    endpoint: String,
    /// 请求路径第一个分段，来自已校验的桶名。
    bucket: String,
    /// 为空或以斜线结尾的目录，列表、上传和播放共用同一边界。
    prefix: String,
    /// 只在本地按请求生成 Authorization，不向 WebView 暴露。
    signer: Signer,
}

impl R2Client {
    /// 使用 R2 默认辖区的账号入口，不接受界面指定的任意服务器地址。
    pub(super) fn new(config: &R2Config) -> Result<Self, String> {
        Self::with_endpoint(
            config,
            &format!("https://{}.r2.cloudflarestorage.com", config.account_id),
        )
    }

    /// 仅单元测试与调试版桌面集成测试允许注入回环入口，回环请求禁用系统代理。
    ///
    /// # Errors
    /// 入口与账号不匹配、地址无效或 HTTP 初始化失败时返回固定提示。
    pub(crate) fn with_endpoint(config: &R2Config, endpoint: &str) -> Result<Self, String> {
        let loopback = cfg!(any(test, debug_assertions))
            && endpoint
                .strip_prefix("http://127.0.0.1:")
                .and_then(|port| port.parse::<u16>().ok())
                .is_some();
        if !loopback
            && (config.account_id.len() != 32
                || !config.account_id.bytes().all(|b| b.is_ascii_hexdigit())
                || endpoint != format!("https://{}.r2.cloudflarestorage.com", config.account_id))
        {
            return Err("R2 账号地址无效".into());
        }
        let builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .cookie_store(false)
            .no_gzip()
            .connect_timeout(Duration::from_secs(10));
        let builder = if loopback {
            builder.no_proxy()
        } else {
            builder.https_only(true)
        };
        Ok(Self {
            http: builder.build().map_err(|_| "R2 网络客户端初始化失败")?,
            endpoint: endpoint.to_owned(),
            bucket: config.bucket.clone(),
            prefix: config.prefix.clone(),
            signer: Signer::new(&config.access_key_id, &config.secret_access_key),
        })
    }

    /// 将签名所用的目标和请求头原样发给 reqwest，禁止表单编码将空格改成加号。
    fn request(
        &self,
        method: Method,
        target: &str,
        mut headers: BTreeMap<&'static str, String>,
    ) -> Result<RequestBuilder, String> {
        let (_, host) = self.endpoint.split_once("://").ok_or("R2 入口无效")?;
        headers.insert("host", host.to_string());
        let value = self.signer.authorize(
            method.as_str(),
            target,
            &mut headers,
            OffsetDateTime::now_utc(),
        );
        let mut auth = HeaderValue::from_str(&value).map_err(|_| "R2 凭据格式无效")?;
        auth.set_sensitive(true);
        let mut request = self
            .http
            .request(method, format!("{}{target}", self.endpoint));
        for (name, value) in headers {
            request = request.header(name, value);
        }
        Ok(request.header(AUTHORIZATION, auth))
    }

    /// 幂等读取只对限流和临时服务故障退避重试，条件读取的 412 表示对象已变化。
    async fn get(
        &self,
        target: &str,
        headers: BTreeMap<&'static str, String>,
    ) -> Result<Response, String> {
        for attempt in 0..3 {
            let response = self
                .request(Method::GET, target, headers.clone())?
                .timeout(Duration::from_secs(30))
                .send()
                .await
                .map_err(network_error)?;
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            if attempt == 2
                || !(status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
            {
                return Err(status_error(status));
            }
            drop(response);
            tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
        }
        Err("R2 暂时不可用，请稍后重试".into())
    }

    /// 完整读取当前目录，只有所有分页成功后才返回，避免部分清单覆盖可播放列表。
    pub(super) async fn list(&self) -> Result<Vec<Object>, String> {
        let mut objects = Vec::new();
        let mut cursors = HashSet::new();
        let mut cursor = None;
        for _ in 0..MAX_PAGES {
            let target = list_path(&self.bucket, &self.prefix, cursor.as_deref());
            let response = self.get(&target, BTreeMap::new()).await?;
            let xml = read_bounded(response, MAX_PAGE_BYTES).await?;
            let (page, next) = parse_page(&xml)?;
            if objects.len() + page.len() > MAX_OBJECTS {
                break;
            }
            // 不信任响应中的路径。若包含 URL 点段，reqwest 可能请求到另一个文件。
            objects.extend(
                page.into_iter()
                    .filter(|item| object_path(&self.bucket, &self.prefix, &item.key).is_ok()),
            );
            let Some(token) = next else {
                return Ok(objects);
            };
            if !cursors.insert(token.clone()) {
                return Err("R2 返回了重复的翻页标记，请重新刷新".into());
            }
            cursor = Some(token);
        }
        Err("R2 文件过多，请缩小目录范围后重试".into())
    }

    /// 按闭区间读取指定版本的音频，起止位置以字节计，最大跨度为 2 MiB。
    ///
    /// # Errors
    /// 版本变化、区间越界、响应范围不符或数据截断时拒绝将该段交给本地播放器。
    pub(super) async fn get_range(
        &self,
        object: &Object,
        start: u64,
        end: u64,
    ) -> Result<Vec<u8>, String> {
        if start > end || end >= object.size || end - start >= MAX_RANGE_BYTES {
            return Err("R2 播放范围无效".into());
        }
        let target = object_path(&self.bucket, &self.prefix, &object.key)?;
        let headers = BTreeMap::from([
            ("range", format!("bytes={start}-{end}")),
            ("if-match", object.etag.clone()),
        ]);
        let response = self.get(&target, headers).await?;
        let range = format!("bytes {start}-{end}/{}", object.size);
        if response.status() != StatusCode::PARTIAL_CONTENT
            || response
                .headers()
                .get(CONTENT_RANGE)
                .is_none_or(|value| value != &range)
            || response
                .headers()
                .get(ETAG)
                .is_some_and(|value| value != &object.etag)
        {
            return Err("R2 音频分段或版本不匹配，请刷新云盘".into());
        }
        let size = (end - start + 1) as usize;
        let bytes = read_bounded(response, size).await?;
        if bytes.len() != size {
            return Err("R2 音频分段不完整".into());
        }
        Ok(bytes)
    }

    /// 原子地仅在键不存在时上传，返回 false 表示同名对象已存在，保留其内容。
    ///
    /// `size` 为上传前核实的文件字节数，`body` 为一次性字节流。上传超时需由用户
    /// 重新开始，不能自动重放已消耗的流，较大的音频使用独立的总超时。
    pub(super) async fn put(
        &self,
        key: &str,
        mime: &str,
        size: u64,
        body: Body,
    ) -> Result<bool, String> {
        if size == 0 {
            return Err("无法上传空音频".into());
        }
        let target = object_path(&self.bucket, &self.prefix, key)?;
        let headers = BTreeMap::from([
            ("content-type", mime.to_owned()),
            ("content-length", size.to_string()),
            ("if-none-match", "*".to_owned()),
        ]);
        let response = self
            .request(Method::PUT, &target, headers)?
            .body(body)
            .timeout(Duration::from_secs(15 * 60))
            .send()
            .await
            .map_err(network_error)?;
        match response.status() {
            StatusCode::PRECONDITION_FAILED => Ok(false),
            status if status.is_success() => Ok(true),
            status => Err(status_error(status)),
        }
    }
}

/// 按块校验实际响应长度，防止缺失或虚假的 Content-Length 导致无界分配。
async fn read_bounded(mut response: Response, limit: usize) -> Result<Vec<u8>, String> {
    let declared = response.content_length().unwrap_or(0);
    if declared > limit as u64 {
        return Err("R2 响应超出预期大小".into());
    }
    let mut bytes = Vec::with_capacity(declared as usize);
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if chunk.len() > limit - bytes.len() {
            return Err("R2 响应超出预期大小".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// 网络异常可能包含请求 URL 和对象键，禁止直接打印或转发原始错误。
fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "R2 请求超时，请检查网络后重试".into()
    } else {
        "R2 传输失败，请检查网络或文件后重试".into()
    }
}

/// S3 错误正文可能包含凭据标识或签名信息，界面只接收状态码对应的提示。
fn status_error(status: StatusCode) -> String {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            "R2 鉴权失败，请核对凭据、桶权限和系统时间".into()
        }
        StatusCode::NOT_FOUND => "R2 存储桶或文件不存在".into(),
        StatusCode::PRECONDITION_FAILED | StatusCode::RANGE_NOT_SATISFIABLE => {
            "R2 文件已变化，请刷新云盘".into()
        }
        StatusCode::TOO_MANY_REQUESTS => "R2 请求过于频繁，请稍后重试".into(),
        _ => format!("R2 请求失败（HTTP {}）", status.as_u16()),
    }
}

#[cfg(test)]
pub(super) mod tests {
    //! 回环服务仅返回固定响应，检查签名头存在后立即丢弃，防止失败输出泄漏。

    use ring::rand::{SecureRandom, SystemRandom};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    use super::*;
    use crate::r2::sign::hex;

    /// 为每次测试生成独立的无效凭据，不读取任何环境变量或真实账号。
    pub(in crate::r2) fn config() -> R2Config {
        let mut bytes = [0; 48];
        SystemRandom::new().fill(&mut bytes).unwrap();
        R2Config {
            account_id: "a".repeat(32),
            bucket: "music".into(),
            prefix: "目录/".into(),
            access_key_id: hex(&bytes[..16]),
            secret_access_key: hex(&bytes[16..]),
        }
    }

    /// 构造带明确长度的单次响应，额外响应头须含换行符。
    pub(in crate::r2) fn reply(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    /// 顺序处理请求并只保留非敏感行，以便验证实际发送的路径、请求头和数据。
    async fn server(responses: Vec<String>) -> (R2Client, JoinHandle<Vec<String>>) {
        let (port, task) = serve(responses).await;
        let endpoint = format!("http://127.0.0.1:{port}");
        (R2Client::with_endpoint(&config(), &endpoint).unwrap(), task)
    }

    /// 回环测试保留剔除鉴权头的 HTTP 结构，便于把实际上传的资料用于另一台设备的读取测试。
    pub(in crate::r2) async fn serve(responses: Vec<String>) -> (u16, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let mut received = Vec::new();
            for response in responses {
                let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
                let mut stream = BufReader::new(stream);
                let mut request = String::new();
                let mut signed = false;
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    assert!(stream.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        request.push_str(&line);
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("authorization") {
                            signed = value.contains("AWS4-HMAC-SHA256 Credential=")
                                && value.contains("/auto/s3/aws4_request, SignedHeaders=")
                                && value.contains("Signature=");
                            continue;
                        }
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                        assert!(!matches!(
                            name.to_ascii_lowercase().as_str(),
                            "cookie" | "origin" | "referer"
                        ));
                    }
                    request.push_str(&line);
                }
                assert!(signed);
                let mut body = vec![0; length];
                stream.read_exact(&mut body).await.unwrap();
                request.push_str(&String::from_utf8(body).unwrap());
                received.push(request);
                stream
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
            received
        });
        (port, task)
    }

    /// 下载片段须绑定清单中的对象版本，分页必须保留目录与不透明游标。
    #[tokio::test]
    async fn paginates_and_reads_exact_object_range() {
        let first = r#"<ListBucketResult><EncodingType>url</EncodingType>
            <IsTruncated>true</IsTruncated><NextContinuationToken>a+/=</NextContinuationToken>
            <Contents><Key>%E7%9B%AE%E5%BD%95%2Fs%20%23%2B.mp3</Key><Size>6</Size><ETag>"aa"</ETag></Contents>
            <Contents><Key>outside.mp3</Key><Size>20</Size><ETag>"bb"</ETag></Contents>
            </ListBucketResult>"#;
        let second = r#"<ListBucketResult><IsTruncated>false</IsTruncated>
            <Contents><Key>目录/2.mp3</Key><Size>3</Size><ETag>"cc"</ETag></Contents>
            </ListBucketResult>"#;
        let (client, seen) = server(vec![
            reply("200 OK", "", first),
            reply("200 OK", "", second),
            reply(
                "206 Partial Content",
                "Content-Range: bytes 2-4/6\r\nETag: \"aa\"\r\n",
                "ABC",
            ),
        ])
        .await;
        let songs = client.list().await.unwrap();
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].key, "目录/s #+.mp3");
        assert_eq!(songs[1].key, "目录/2.mp3");
        assert_eq!(client.get_range(&songs[0], 2, 4).await.unwrap(), b"ABC");
        let requests = seen.await.unwrap();
        assert!(requests[0]
            .starts_with("GET /music?encoding-type=url&list-type=2&prefix=%E7%9B%AE%E5%BD%95%2F "));
        assert!(requests[1].starts_with("GET /music?continuation-token=a%2B%2F%3D&encoding-type=url&list-type=2&prefix=%E7%9B%AE%E5%BD%95%2F "));
        assert!(requests[2].starts_with("GET /music/%E7%9B%AE%E5%BD%95/s%20%23%2B.mp3 "));
        assert!(requests[2].contains("range: bytes=2-4\r\n"));
        assert!(requests[2].contains("if-match: \"aa\"\r\n"));
    }

    /// 同一键仅创建一次，冲突时不重试覆盖，服务端拒绝写入时不回传正文。
    #[tokio::test]
    async fn streams_put_and_distinguishes_conflicts_from_errors() {
        let (client, seen) = server(vec![
            reply("200 OK", "", ""),
            reply("412 Precondition Failed", "", ""),
            reply("403 Forbidden", "", "server detail"),
        ])
        .await;
        for result in [Some(true), Some(false), None] {
            let stream = futures_util::stream::iter([
                Ok::<_, std::io::Error>(b"AB".to_vec()),
                Ok(b"CD".to_vec()),
            ]);
            let upload = client
                .put("目录/1.aac", "audio/aac", 4, Body::wrap_stream(stream))
                .await;
            if let Some(created) = result {
                assert_eq!(upload.unwrap(), created);
            } else {
                assert_eq!(
                    upload.unwrap_err(),
                    "R2 鉴权失败，请核对凭据、桶权限和系统时间"
                );
            }
        }
        for request in seen.await.unwrap() {
            assert!(request.starts_with("PUT /music/%E7%9B%AE%E5%BD%95/1.aac "));
            assert!(request.contains("if-none-match: *\r\n"));
            assert!(request.contains("content-length: 4\r\n"));
            assert!(request.contains("content-type: audio/aac\r\n"));
            assert!(request.contains("x-amz-content-sha256: UNSIGNED-PAYLOAD\r\n"));
            assert!(request.ends_with("ABCD"));
        }
    }

    /// 拒绝整首回退、错误区间、截断、超长响应、版本不一致和无效区间。
    #[tokio::test]
    async fn refuses_invalid_or_stale_ranges() {
        let object = Object {
            key: "目录/a.mp3".into(),
            size: 8,
            etag: "\"aa\"".into(),
        };
        let range = "Content-Range: bytes 1-3/8\r\n";
        let cases = vec![
            reply("200 OK", "", "12345678"),
            reply(
                "206 Partial Content",
                "Content-Range: bytes 2-4/8\r\n",
                "123",
            ),
            reply("206 Partial Content", range, "12"),
            reply("206 Partial Content", range, "1234"),
            reply(
                "206 Partial Content",
                &format!("{range}ETag: \"bb\"\r\n"),
                "123",
            ),
            reply("412 Precondition Failed", "", ""),
        ];
        let count = cases.len();
        let (client, seen) = server(cases).await;
        assert!(client.get_range(&object, 3, 2).await.is_err());
        assert!(client.get_range(&object, 0, 8).await.is_err());
        for _ in 0..count {
            assert!(client.get_range(&object, 1, 3).await.is_err());
        }
        assert_eq!(seen.await.unwrap().len(), count);
    }

    /// 服务端重复游标时中止刷新，且不跟随跳转把签名请求转发到其他主机。
    #[tokio::test]
    async fn rejects_cursor_loops_and_redirects() {
        let page = reply("200 OK", "", "<ListBucketResult><IsTruncated>true</IsTruncated><NextContinuationToken>x</NextContinuationToken></ListBucketResult>");
        let (client, seen) = server(vec![
            page.clone(),
            page,
            reply("302 Found", "Location: /other\r\n", ""),
        ])
        .await;
        assert!(client.list().await.err().unwrap().contains("重复"));
        assert_eq!(
            client.list().await.err().unwrap(),
            "R2 请求失败（HTTP 302）"
        );
        assert_eq!(seen.await.unwrap().len(), 3);
        assert!(R2Client::with_endpoint(&config(), "https://example.invalid").is_err());
        assert!(R2Client::with_endpoint(&config(), "http://127.0.0.1:1@example.invalid").is_err());
    }
}
