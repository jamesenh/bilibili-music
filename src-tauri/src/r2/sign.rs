//! 构造 R2 的 S3 路径、查询串和 SigV4 请求头，仅使用调用方传入的时间与数据。

use std::collections::BTreeMap;
use std::fmt::Write;

use ring::{digest, hmac};
use time::{OffsetDateTime, UtcOffset};
use urlencoding::encode;

/// 列表参数名固定，按 SigV4 的字典序拼接，游标和目录中的斜杠也必须编码。
pub(super) fn list_path(bucket: &str, prefix: &str, cursor: Option<&str>) -> String {
    let mut path = format!("/{bucket}?");
    if let Some(value) = cursor {
        path.push_str(&format!("continuation-token={}&", encode(value)));
    }
    path.push_str("encoding-type=url&list-type=2");
    if !prefix.is_empty() {
        path.push_str(&format!("&prefix={}", encode(prefix)));
    }
    path
}

/// 按原始 UTF-8 字节编码对象键，保留路径分隔符，拒绝 URL 库会自动折叠的点段。
pub(super) fn object_path(bucket: &str, prefix: &str, key: &str) -> Result<String, String> {
    if key.is_empty()
        || key.len() > 1024
        || !key.starts_with(prefix)
        || key.split('/').any(|part| matches!(part, "." | ".."))
    {
        return Err("R2 文件路径无效或超出当前目录".into());
    }
    let path = key.split('/').map(encode).collect::<Vec<_>>().join("/");
    Ok(format!("/{bucket}/{path}"))
}

/// SigV4 摘要和签名都使用小写十六进制，区别于路径的百分号编码。
pub(super) fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(result, "{byte:02x}").expect("写入内存字符串不会失败");
    }
    result
}

/// 持有单次连接的签名材料，拒绝派生调试输出，避免凭据被异常信息带出。
pub(super) struct Signer {
    /// 仅用于填充鉴权请求头。
    access_key_id: String,
    /// 由带 AWS4 前缀的密钥创建，后续请求无需保留原始密钥文本。
    root: hmac::Key,
}

impl Signer {
    /// 只用 ring 提供的 HMAC-SHA256 完成签名所需的密钥运算。
    pub(super) fn new(access_key_id: &str, secret: &str) -> Self {
        Self {
            access_key_id: access_key_id.to_owned(),
            root: hmac::Key::new(hmac::HMAC_SHA256, format!("AWS4{secret}").as_bytes()),
        }
    }

    /// 为实际发送的路径、查询串及小写有序请求头签名，同时补入 AWS 必需的两个头。
    ///
    /// `target` 必须已按 S3 规则编码，`now` 来自发起本次请求的客户端。
    /// PUT 使用 HTTPS 下的 UNSIGNED-PAYLOAD，单次流式上传无需先读一遍整首歌曲。
    pub(super) fn authorize(
        &self,
        method: &str,
        target: &str,
        headers: &mut BTreeMap<&'static str, String>,
        now: OffsetDateTime,
    ) -> String {
        let utc = now.to_offset(UtcOffset::UTC);
        let date = format!(
            "{:04}{:02}{:02}",
            utc.year(),
            u8::from(utc.month()),
            utc.day()
        );
        let instant = format!(
            "{date}T{:02}{:02}{:02}Z",
            utc.hour(),
            utc.minute(),
            utc.second()
        );
        let payload = if method == "PUT" {
            "UNSIGNED-PAYLOAD".to_owned()
        } else {
            hex(digest::digest(&digest::SHA256, b"").as_ref())
        };
        headers.insert("x-amz-date", instant.clone());
        headers.insert("x-amz-content-sha256", payload.clone());

        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut canonical = format!("{method}\n{path}\n{query}\n");
        for (key, value) in headers.iter() {
            let normalized = value.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            canonical.push_str(&format!("{key}:{normalized}\n"));
        }
        let names = headers.keys().copied().collect::<Vec<_>>().join(";");
        canonical.push_str(&format!("\n{names}\n{payload}"));

        let hash = hex(digest::digest(&digest::SHA256, canonical.as_bytes()).as_ref());
        // R2 约定使用 auto 区域，每个 UTC 日期都独立派生签名密钥。
        let scope = format!("{date}/auto/s3/aws4_request");
        let to_sign = format!("AWS4-HMAC-SHA256\n{instant}\n{scope}\n{hash}");
        let key = scope.split('/').fold(self.root.clone(), |key, field| {
            let next = hmac::sign(&key, field.as_bytes());
            hmac::Key::new(hmac::HMAC_SHA256, next.as_ref())
        });
        let signature = hex(hmac::sign(&key, to_sign.as_bytes()).as_ref());
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={names}, Signature={signature}",
            self.access_key_id
        )
    }
}

#[cfg(test)]
mod tests {
    //! 离线核对签名输入编码和固定时间下的请求签名。
    use super::*;

    /// 目录和对象分别编码，保留重复斜线与字面量百分号，禁止点段绕开目录。
    #[test]
    fn encodes_keys_and_cursors_exactly_once() {
        assert_eq!(
            object_path("demo", "夏/", "夏//01+ #?%2F.mp3").unwrap(),
            "/demo/%E5%A4%8F//01%2B%20%23%3F%252F.mp3"
        );
        assert_eq!(
            list_path("demo", "夏/", Some("x/+=&")),
            "/demo?continuation-token=x%2F%2B%3D%26&encoding-type=url&list-type=2&prefix=%E5%A4%8F%2F"
        );
        for key in ["夏天/01.mp3", "夏/../01.mp3", "夏/./01.mp3"] {
            assert!(object_path("demo", "夏/", key).is_err());
        }
    }

    /// 用递增字节构造固定输入，与 Node crypto 独立计算的签名摘要前缀交叉验证。
    #[test]
    fn signs_r2_range_with_auto_scope() {
        let synthetic = hex(&(0..32).collect::<Vec<_>>());
        let signer = Signer::new(&synthetic[..32], &synthetic);
        let mut headers = BTreeMap::from([
            ("range", "bytes=3-6".to_string()),
            ("host", "example.invalid".to_string()),
            ("if-match", "\"etag1\"".to_string()),
        ]);
        let value = signer.authorize(
            "GET",
            &object_path("demo", "", "夏 + #/01.mp3").unwrap(),
            &mut headers,
            OffsetDateTime::from_unix_timestamp(1_735_787_045).unwrap(),
        );
        assert_eq!(headers["x-amz-date"], "20250102T030405Z");
        assert!(value.contains("/20250102/auto/s3/aws4_request, SignedHeaders=host;if-match;range;x-amz-content-sha256;x-amz-date, Signature="));
        let signature = value.split_once("Signature=").unwrap().1;
        let hash = digest::digest(&digest::SHA256, signature.as_bytes());
        assert_eq!(hex(&hash.as_ref()[..12]), "788d0bb586dc4f687920e534");
    }
}
