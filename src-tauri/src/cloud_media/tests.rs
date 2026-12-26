//! 用隔离的静音文件和本机回环服务验证标签读取、图像格式和网络边界。

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture};
use lofty::prelude::{Accessor, TagExt};
use lofty::tag::{Tag, TagType};
use ring::rand::{SecureRandom, SystemRandom};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::*;

/// 使用仓库内已有的真实 PNG 图标，不依赖用户专辑或外网图片。
const PNG: &[u8] = include_bytes!("../../icons/32x32.png");

/// 在独立、无音频扩展名的文件中写入样本，刻意将偏移留在末尾。
fn sample(bytes: &[u8]) -> (PathBuf, File) {
    let mut id = [0; 16];
    SystemRandom::new().fill(&mut id).unwrap();
    let path = std::env::temp_dir().join(format!("cloud-media-{}.part", u128::from_le_bytes(id)));
    let mut file = OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    file.write_all(bytes).unwrap();
    (path, file)
}

/// 从临时文件内容识别 WAV，读取实际时长、中文字段与内嵌封面，后续上传从零开始。
#[test]
fn reads_tags_and_artwork_by_content() {
    // 单声道、每秒 8000 个 8 位样本，共一秒静音。
    let mut wav = b"RIFF\x64\x1f\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\x40\x1f\0\0".to_vec();
    wav.resize(8044, 128);
    let (path, mut file) = sample(&wav);
    let mut tags = Tag::new(TagType::Id3v2);
    tags.set_title("  静音样本  ".into());
    tags.set_artist("测试作者".into());
    tags.push_picture(
        Picture::unchecked(include_bytes!("../../icons/64x64.png").to_vec())
            .mime_type(MimeType::Png)
            .pic_type(PictureType::CoverBack)
            .build(),
    );
    tags.push_picture(
        Picture::unchecked(PNG.to_vec())
            .mime_type(MimeType::Png)
            .pic_type(PictureType::CoverFront)
            .build(),
    );
    file.rewind().unwrap();
    tags.save_to(&mut file, WriteOptions::default()).unwrap();
    let info = read_tags(file.try_clone().unwrap());
    let offset = file.stream_position().unwrap();
    drop(file);
    std::fs::remove_file(path).unwrap();
    assert_eq!(offset, 0);
    assert_eq!(info.title, "静音样本");
    assert_eq!(info.artist, "测试作者");
    assert_eq!(info.duration, 1);
    assert_eq!(info.cover.as_deref(), Some(PNG));
}

/// 对无法识别的音频保留空资料，允许调用方按文件名继续上传。
#[test]
fn corrupt_audio_has_no_metadata() {
    let (path, file) = sample(b"unrecognized media");
    let info = read_tags(file);
    std::fs::remove_file(path).unwrap();
    assert!(info.title.is_empty() && info.artist.is_empty() && info.cover.is_none());
    assert_eq!(info.duration, 0);
}

/// 识别真实图片容器的关键段，拒绝伪造文件头、SVG、超大画布和截断文件。
#[test]
fn restricts_images_to_bounded_raster_data() {
    assert_eq!(cover_mime(PNG), Some("image/png"));
    let jpeg = b"\xff\xd8\xff\xc0\0\x0b\x08\0\x01\0\x01\x01\x01\x11\0\xff\xda\0\x08\x01\x01\0\0\x3f\0\x01\xff\xd9";
    assert_eq!(cover_mime(jpeg), Some("image/jpeg"));
    let webp = b"RIFF\x12\0\0\0WEBPVP8L\x06\0\0\0\x2f\0\0\0\0\0";
    assert_eq!(cover_mime(webp), Some("image/webp"));
    let lossy = b"RIFF\x18\0\0\0WEBPVP8 \x0b\0\0\0\0\0\0\x9d\x01\x2a\x01\0\x01\0\0\0";
    assert_eq!(cover_mime(lossy), Some("image/webp"));
    let mut extended = b"RIFF\x24\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\0\0\0\0\0\0".to_vec();
    extended.extend_from_slice(&webp[12..]);
    assert_eq!(cover_mime(&extended), Some("image/webp"));
    extended[20] = 2;
    assert_eq!(cover_mime(&extended), None);
    for image in [PNG, jpeg, webp, lossy] {
        for last in 0..image.len() {
            assert_eq!(cover_mime(&image[..last]), None);
        }
    }
    let mut huge = PNG.to_vec();
    huge[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(cover_mime(&huge), None);
    assert_eq!(cover_mime(b"<svg onload='alert()'></svg>"), None);
    assert_eq!(cover_mime(&vec![0; MAX_COVER_BYTES + 1]), None);
}

/// 信任范围按完整主机判断，禁止非标准端口、伪装域名以及携带凭据或查询参数的地址。
#[test]
fn allows_only_bilibili_image_hosts() {
    for url in [
        "//i0.hdslb.com/cover.jpg",
        "http://i1.hdslb.com/bfs/a.jpg",
        "https://i2.hdslb.com/b.png@320w.webp",
    ] {
        assert_eq!(trusted_cover(url).unwrap().scheme(), "https");
    }
    for url in [
        "https://i0.hdslb.com.example.invalid/a.png",
        "https://example.invalid@i0.hdslb.com/a.png",
        "https://i1.hdslb.com:443/a.jpg",
        "https://i1.hdslb.com:8443/a.jpg",
        "https://i2.hdslb.com/a.png?query",
        "https://i2.hdslb.com/a.png#fragment",
        "http://127.0.0.1/cover",
        "file:///a.png",
        "data:image/png,abc",
        "https://@i0.hdslb.com/a.png",
    ] {
        assert!(trusted_cover(url).is_none());
    }
}

/// 回环响应只返回固定内容，拒绝图片请求夹带来源站账号、云盘鉴权或跨站 Origin。
async fn serve(headers: &'static str, body: &'static [u8]) -> Result<Vec<u8>, String> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut referer = false;
        loop {
            let mut line = String::new();
            assert!(stream.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            let line = line.to_ascii_lowercase();
            assert!(
                !line.starts_with("cookie:")
                    && !line.starts_with("authorization:")
                    && !line.starts_with("origin:")
            );
            referer |= line == "referer: https://www.bilibili.com/\r\n";
        }
        assert!(referer);
        stream
            .get_mut()
            .write_all(headers.as_bytes())
            .await
            .unwrap();
        stream.get_mut().write_all(body).await.unwrap();
    });
    let result = fetch_loopback_cover(port).await;
    task.await.unwrap();
    result
}

/// 封面请求不得跟随跳转、采用过大的声明长度或仅凭响应头信任非图片内容。
#[tokio::test]
async fn isolated_cover_requests_check_response_and_never_follow_redirects() {
    assert!(fetch_cover("http://127.0.0.1/cover").await.is_err());
    let ok = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: image/png\r\n\r\n";
    assert_eq!(serve(ok, PNG).await.unwrap(), PNG);
    assert!(serve(ok, b"<svg/>").await.is_err());
    assert_eq!(
        serve(
            "HTTP/1.1 302 Found\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n",
            b""
        )
        .await
        .unwrap_err(),
        "获取封面失败（HTTP 302）"
    );
    assert_eq!(
        serve("HTTP/1.1 200 OK\r\nContent-Length: 2097153\r\n\r\n", b"")
            .await
            .unwrap_err(),
        "封面超过 2 MiB"
    );
}
