//! 解析 S3 ListObjectsV2 的 XML 结果，不读取配置、网络或本地曲库。

use serde::Deserialize;

/// 播放和缓存需要的最小对象信息。
#[derive(Clone, Deserialize)]
pub(crate) struct Object {
    /// 完整对象键，保留目录层级及原始大小写。
    #[serde(rename = "Key")]
    pub key: String,
    /// 媒体字节总数，供播放端核对分段的范围。
    #[serde(rename = "Size")]
    pub size: u64,
    /// 强实体标签，保留双引号用于 If-Match，防止同名文件的不同版本交错播放。
    #[serde(rename = "ETag")]
    pub etag: String,
}

/// 一页列表的传输结构，忽略本地播放无需使用的存储类型、修改日期等字段。
#[derive(Deserialize)]
struct Listing {
    /// 没有文件时 S3 会省略所有 Contents 元素。
    #[serde(default, rename = "Contents")]
    objects: Vec<Object>,
    /// 明确表示是否需要继续翻页，缺失视为响应损坏。
    #[serde(rename = "IsTruncated")]
    truncated: bool,
    /// 服务端提供的不透明翻页标记，不按对象键进行解码。
    #[serde(rename = "NextContinuationToken")]
    cursor: Option<String>,
    /// 仅在返回 url 编码标记时还原对象名，避免将文件名中的百分号误认为转义。
    #[serde(rename = "EncodingType")]
    encoding: Option<String>,
}

/// 返回已规范化的文件清单和下一页游标，拒绝不完整的响应和无效的版本信息。
///
/// # Errors
/// XML 格式错误、编码未知、缺少分页标记或 ETag 无效时只返回固定提示。
pub(super) fn parse_page(xml: &[u8]) -> Result<(Vec<Object>, Option<String>), String> {
    let mut page: Listing = quick_xml::de::from_reader(xml).map_err(|_| "R2 文件清单格式异常")?;
    let encoded = match page.encoding.as_deref() {
        Some("url") => true,
        None => false,
        _ => return Err("R2 文件清单编码不支持".into()),
    };
    if page.objects.len() > 1000 {
        return Err("R2 单页文件数量异常".into());
    }
    for object in &mut page.objects {
        if encoded {
            object.key = urlencoding::decode(&object.key)
                .map_err(|_| "R2 文件名编码无效")?
                .into_owned();
        }
        // 只有有效的单个标签才能进入 If-Match，禁止空值、通配符或多值条件。
        let tag = object
            .etag
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(&object.etag);
        if tag.is_empty()
            || tag.len() > 128
            || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("R2 文件版本标记无效".into());
        }
        object.etag = format!("\"{tag}\"");
    }
    let cursor = if page.truncated {
        Some(
            page.cursor
                .filter(|value| !value.is_empty() && value.len() <= 8192)
                .ok_or("R2 文件清单缺少有效的翻页标记")?,
        )
    } else {
        None
    };
    Ok((page.objects, cursor))
}

#[cfg(test)]
mod tests {
    //! 用固定 XML 检查分页与对象键解码。
    use super::*;

    /// 兼容未编码的 XML 实体和空桶，保留文件名中的字面百分号。
    #[test]
    fn accepts_escaped_keys_and_empty_bucket() {
        let (objects, next) = parse_page(
            br#"<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
            <IsTruncated>false</IsTruncated>
            <Contents><Key>%2F&amp;1.ogg</Key><Size>2</Size><ETag>&quot;abc-2&quot;</ETag></Contents>
            </ListBucketResult>"#,
        )
        .unwrap();
        assert_eq!(objects[0].key, "%2F&1.ogg");
        assert_eq!(objects[0].etag, "\"abc-2\"");
        assert!(next.is_none());
        let (objects, _) =
            parse_page(b"<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>")
                .unwrap();
        assert!(objects.is_empty());
    }

    /// 不允许服务端错误、翻页标记丢失或标签异常伪装成完整清单。
    #[test]
    fn rejects_malformed_listing() {
        for xml in [
            "<Error><Code>AccessDenied</Code></Error>",
            "<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>",
            "<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>a</Key><Size>1</Size><ETag>*</ETag></Contents></ListBucketResult>",
        ] {
            assert!(parse_page(xml.as_bytes()).is_err());
        }
    }
}
