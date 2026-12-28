//! 使用独立回环和临时曲库验证连接替换、目录范围、点播授权、分片顺序和缓存上传。

use std::sync::Arc;

use tauri::http::Request;
use tokio::{
    fs,
    net::TcpListener,
    time::{timeout, Duration},
};

use super::{
    client::tests::{config, reply, serve},
    model::cache_name,
    nonce, R2Drive,
};
use crate::{cache::audio_sample, db::LibraryDb, models::CachedTrackItem};

/// 返回一首歌曲、一个错误前缀和一个非音频文件，只有第一项可点播。
fn listing() -> String {
    reply(
        "200 OK",
        "",
        r#"<ListBucketResult><IsTruncated>false</IsTruncated>
        <Contents><Key>目录/第一首.mp3</Key><Size>6</Size><ETag>"v1"</ETag></Contents>
        <Contents><Key>目录外/第二首.mp3</Key><Size>6</Size><ETag>"v2"</ETag></Contents>
        <Contents><Key>目录/封面.jpg</Key><Size>4</Size><ETag>"v3"</ETag></Contents>
        </ListBucketResult>"#,
    )
}

/// 校验连接只回传公开配置和授权状态，刷新失败仍可使用上一份已验证清单。
#[tokio::test]
async fn failed_switch_retains_authorization_and_disconnect_revokes_it() {
    let drive = R2Drive::default();
    let (port, requests) = serve(vec![
        listing(),
        reply("403 Forbidden", "", "untrusted"),
        reply("200 OK", "", "<Error/>"),
        reply(
            "206 Partial Content",
            "Content-Range: bytes 0-5/6\r\n",
            "ABCDEF",
        ),
    ])
    .await;
    drive.port.set(port).unwrap();
    let mut initial = config();
    initial.prefix = "/目录".into();
    let connected = drive.connect(initial).await.unwrap();
    let summary = serde_json::to_value(&connected).unwrap();
    assert_eq!(summary.as_object().unwrap().len(), 5);
    assert_eq!(summary["autoCache"], false);
    assert!(!summary["connectionId"].as_str().unwrap().is_empty());
    let safe = serde_json::to_value(&connected.location).unwrap();
    assert_eq!(safe.as_object().unwrap().len(), 3);
    assert_eq!(safe["prefix"], "目录/");
    assert!(safe.get("accountId").is_some() && safe.get("bucket").is_some());
    let songs = drive.list().await.unwrap();
    assert_eq!(songs.len(), 1);
    let mut other = config();
    other.bucket = "other".into();
    assert!(drive.connect(other).await.is_err());
    assert_eq!(drive.status().await.unwrap().location.bucket, "music");
    assert!(drive.list().await.is_err());
    assert!(drive.resolve("目录/第一首.mp3").await.is_err());
    let audio = drive.resolve(&songs[0].id).await.unwrap().unwrap();
    let url = format!("r2audio://localhost/{}", audio.local_path);
    let request = |range| {
        Request::builder()
            .uri(&url)
            .header("Range", range)
            .body(Vec::new())
            .unwrap()
    };
    let response = drive.serve(request("bytes=2-4")).await;
    assert_eq!(response.status(), 206);
    assert_eq!(response.headers()["content-range"], "bytes 2-4/6");
    assert_eq!(response.body(), b"CDE");
    assert_eq!(drive.serve(request("bytes=6-")).await.status(), 416);
    assert_eq!(
        drive
            .serve(Request::builder().uri("/wrong").body(vec![]).unwrap())
            .await
            .status(),
        404
    );
    drive.disconnect().await.unwrap();
    assert_eq!(drive.serve(request("bytes=0-")).await.status(), 404);
    assert!(drive.status().await.is_none());
    assert!(drive.resolve(&songs[0].id).await.is_err());
    assert_eq!(requests.await.unwrap().len(), 4);
}

/// 失效的连接请求即便晚到，也不允许重新启用已经断开的桶。
#[tokio::test]
async fn late_connection_cannot_restore_disconnected_bucket() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let drive = Arc::new(R2Drive::default());
    drive
        .port
        .set(listener.local_addr().unwrap().port())
        .unwrap();
    let connecting = drive.clone();
    let task = tokio::spawn(async move { connecting.connect(config()).await });
    let (mut socket, _) = timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut buffer = [0; 4096];
    assert!(socket.read(&mut buffer).await.unwrap() > 0);
    drive.disconnect().await.unwrap();
    socket.write_all(listing().as_bytes()).await.unwrap();
    assert!(task.await.unwrap().is_err());
    assert!(drive.status().await.is_none());
}

/// 只在这台设备明确授权的目的地恢复自动缓存，重连后旧标识不能代为授权。
#[tokio::test]
async fn opt_in_belongs_to_one_device_and_destination() {
    let root = std::env::temp_dir().join(format!("bili-choice-{}", nonce().unwrap()));
    fs::create_dir(&root).await.unwrap();
    let path = root.join("config.json");
    fs::write(&path, br#"{"volume":37}"#).await.unwrap();
    let choices = Arc::new(crate::config::Config::new(path.clone()));
    let first = R2Drive::with_config(choices.clone());
    let second = R2Drive::with_config(choices.clone());
    let (port, requests) = serve(vec![listing(), listing(), listing(), listing()]).await;
    first.port.set(port).unwrap();
    second.port.set(port).unwrap();
    let initial = first.connect(config()).await.unwrap();
    assert!(!initial.auto_cache);
    assert!(first.set_auto_cache("invalid", true).await.is_err());
    assert_eq!(fs::read(&path).await.unwrap(), br#"{"volume":37}"#);
    first
        .set_auto_cache(&initial.connection_id, true)
        .await
        .unwrap();
    first.disconnect().await.unwrap();
    let mut other = config();
    other.prefix = "其他".to_owned();
    assert!(!second.connect(other).await.unwrap().auto_cache);
    let mut other = config();
    other.bucket = "other".to_owned();
    assert!(!second.connect(other).await.unwrap().auto_cache);
    let renewed = second.connect(config()).await.unwrap();
    assert!(renewed.auto_cache);
    assert_ne!(renewed.connection_id, initial.connection_id);
    assert!(second
        .set_auto_cache(&initial.connection_id, false)
        .await
        .is_err());
    assert!(second.status().await.unwrap().auto_cache);
    second
        .set_auto_cache(&renewed.connection_id, false)
        .await
        .unwrap();
    assert_eq!(choices.load().volume, 37);
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(saved.as_object().unwrap().len(), 2);
    assert_eq!(
        saved["cloud_auto_cache"],
        serde_json::json!({(renewed.location.destination_id()): false})
    );
    assert_eq!(requests.await.unwrap().len(), 4);
    fs::remove_dir_all(root).await.unwrap();
}

/// 同名旧对象只有与本机字节一致才能补传信息，其他设备可只凭云端对象重建曲目。
#[tokio::test]
async fn repair_only_matching_audio_and_reload_without_local_library() {
    let drive = R2Drive::default();
    let conflict = reply("412 Precondition Failed", "", "");
    let audio = reply(
        "206 Partial Content",
        "Content-Range: bytes 0-5/6\r\n",
        "ABCDEF",
    );
    let (port, requests) = serve(vec![
        listing(),
        conflict.clone(),
        audio.clone(),
        conflict,
        audio,
        reply("200 OK", "", ""),
    ])
    .await;
    drive.port.set(port).unwrap();
    drive.connect(config()).await.unwrap();
    for bytes in [b"ABCXYZ", b"ABCDEF"] {
        let id = drive.begin_upload("第一首.mp3".into(), 6).await.unwrap();
        drive.append_upload(&id, 0, bytes).await.unwrap();
        assert_eq!(drive.finish_upload(&id).await.unwrap(), bytes == b"ABCDEF");
    }
    drive.disconnect().await.unwrap();
    let sent = requests.await.unwrap();
    assert_eq!(sent.len(), 6);
    assert!(sent[5].contains(".mp3.bilimusic.json "));
    let json = sent[5].split_once("\r\n\r\n").unwrap().1;
    let xml = format!(
        r#"<ListBucketResult><IsTruncated>false</IsTruncated>
        <Contents><Key>目录/迁入.mp3.bilimusic.json</Key><Size>{}</Size><ETag>"json"</ETag></Contents>
        <Contents><Key>目录/迁入.mp3</Key><Size>6</Size><ETag>"new"</ETag></Contents>
        </ListBucketResult>"#,
        json.len()
    );
    let listing = reply("200 OK", "", &xml);
    let (port, requests) = serve(vec![
        listing.clone(),
        reply(
            "206 Partial Content",
            &format!(
                "Content-Range: bytes 0-{}/{}\r\n",
                json.len() - 1,
                json.len()
            ),
            json,
        ),
        listing,
    ])
    .await;
    let other = R2Drive::default();
    other.port.set(port).unwrap();
    other.connect(config()).await.unwrap();
    for _ in 0..2 {
        let songs = other.list().await.unwrap();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].title, "第一首");
        assert_eq!(songs[0].key, "目录/迁入.mp3");
    }
    assert_eq!(
        requests.await.unwrap().len(),
        3,
        "资料版本未变时不应重复获取"
    );
}

/// 分片必须按序确认，云端资料缺少标签时回退到文件名。
#[tokio::test]
async fn file_chunks_cannot_cross_transfers_or_declared_length() {
    let drive = R2Drive::default();
    let (port, requests) = serve(vec![
        listing(),
        reply("200 OK", "", ""),
        reply("200 OK", "", ""),
    ])
    .await;
    drive.port.set(port).unwrap();
    drive.connect(config()).await.unwrap();
    assert!(drive.begin_upload("../越界.m4a".into(), 3).await.is_err());
    let id = drive.begin_upload("上传.wav".into(), 4).await.unwrap();
    assert!(drive.begin_upload("冲突.wav".into(), 4).await.is_err());
    assert!(drive.append_upload("wrong", 0, b"A").await.is_err());
    assert!(drive.append_upload(&id, 1, b"B").await.is_err());
    assert!(drive.append_upload(&id, 0, b"AB").await.unwrap());
    assert!(drive.append_upload(&id, 0, b"AB").await.is_err());
    assert!(drive.append_upload(&id, 2, b"CDE").await.is_err());
    assert!(drive.append_upload(&id, 2, b"CD").await.unwrap());
    assert!(drive.finish_upload(&id).await.unwrap());
    assert!(drive.finish_upload(&id).await.is_err());
    let sent = requests.await.unwrap();
    assert!(sent[1].ends_with("ABCD"));
    assert!(sent[2].contains(".wav.bilimusic.json "));
    assert!(sent[2].contains(r#""title":"上传""#));
}

/// 未索引文件、无效音频或越界路径不得上传，分 P 资料不应带有本机位置。
#[tokio::test]
async fn uploads_only_indexed_cache_files_and_distinguishes_pages() {
    let root = std::env::temp_dir().join(format!("bili-r2-{}", nonce().unwrap()));
    fs::create_dir(&root).await.unwrap();
    let db = LibraryDb::open_at(root.join("library.db")).unwrap();
    let cache = root.join("Cache");
    fs::create_dir(&cache).await.unwrap();
    let drive = R2Drive::default();
    let (port, requests) = serve(vec![
        listing(),
        reply("200 OK", "", ""),
        reply("200 OK", "", ""),
    ])
    .await;
    drive.port.set(port).unwrap();
    drive.connect(config()).await.unwrap();
    let upload = |name: &str| drive.upload_cached(db.clone(), cache.clone(), name.to_owned(), None);
    let path = cache.join("indexed.m4a");
    let audio = audio_sample(b"data");
    fs::write(&path, &audio).await.unwrap();
    assert!(upload("indexed.m4a").await.is_err());
    assert!(upload("../indexed.m4a").await.is_err());
    let mut item = CachedTrackItem {
        file_name: "indexed.m4a".into(),
        bvid: "BVexample".into(),
        cid: 1,
        page_index: 1,
        title: "合集".into(),
        part: "同名/单曲".into(),
        artist: String::new(),
        cover: String::new(),
        duration: 5,
        quality_id: 30280,
        codec: "mp4a.40.2".into(),
        bandwidth: 0,
        size_bytes: audio.len() as i64,
        cached_at: 0,
        file_path: String::new(),
    };
    db.record_cache_index(&item).unwrap();
    // 文件长度与索引相同仍须检查内容，防止旧版下载的网页流入云存储。
    fs::write(&path, vec![b' '; audio.len()]).await.unwrap();
    assert!(upload("indexed.m4a").await.is_err());
    fs::write(&path, &audio).await.unwrap();
    let first = cache_name(&item);
    assert!(first.starts_with("同名_单曲 [bm-"));
    item.cid += 1;
    assert_ne!(cache_name(&item), first);
    item.cid -= 1;
    item.quality_id = 30216;
    assert_ne!(cache_name(&item), first);
    assert!(upload("indexed.m4a").await.unwrap());
    let sent = requests.await.unwrap();
    assert!(sent[1].ends_with("data"));
    assert_eq!(sent[1].split_once("\r\n\r\n").unwrap().1.as_bytes(), audio);
    assert!(sent[2].contains(".m4a.bilimusic.json "));
    assert!(sent[2].contains(r#""cid":1"#));
    assert!(!sent[2].contains("indexed.m4a"));

    // 换到另一个独立连接后，已有分 P 的资料由桶内 JSON 恢复，自动缓存不能再次发送音频正文。
    let json = sent[2].split_once("\r\n\r\n").unwrap().1;
    let xml = format!(
        r#"<ListBucketResult><IsTruncated>false</IsTruncated>
        <Contents><Key>目录/{first}</Key><Size>{}</Size><ETag>"audio"</ETag></Contents>
        <Contents><Key>目录/{first}.bilimusic.json</Key><Size>{}</Size><ETag>"info"</ETag></Contents>
        </ListBucketResult>"#,
        audio.len(),
        json.len()
    );
    let (port, reads) = serve(vec![
        reply("200 OK", "", &xml),
        reply(
            "206 Partial Content",
            &format!(
                "Content-Range: bytes 0-{}/{}\r\n",
                json.len() - 1,
                json.len()
            ),
            json,
        ),
    ])
    .await;
    let other = R2Drive::with_config(Arc::new(crate::config::Config::new(
        root.join("config.json"),
    )));
    other.port.set(port).unwrap();
    let connection = other.connect(config()).await.unwrap();
    let auto = || {
        other.upload_cached(
            db.clone(),
            cache.clone(),
            "indexed.m4a".into(),
            Some(&connection.connection_id),
        )
    };
    assert!(auto().await.is_err(), "未开启前须拒绝自动任务");
    other
        .set_auto_cache(&connection.connection_id, true)
        .await
        .unwrap();
    assert!(!auto().await.unwrap(), "另一台设备已存储的歌曲应跳过");
    assert_eq!(reads.await.unwrap().len(), 2);
    // 即使仍是有效音频，文件大小与登记值不一致时也不能上传。
    fs::write(&path, audio_sample(b"changed")).await.unwrap();
    assert!(upload("indexed.m4a").await.is_err());
    fs::remove_file(&path).await.unwrap();
    assert!(upload("indexed.m4a").await.is_err());
    drop(db);
    fs::remove_dir_all(root).await.unwrap();
}

/// 独立的凭据库替身，跨两个驱动实例保留记录，不访问系统钥匙串。
#[derive(Default)]
struct TestVault {
    /// 单条完整的已验证配置。
    value: std::sync::Mutex<Option<Vec<u8>>>,
    /// 模拟系统拒绝写入或删除。
    locked: std::sync::atomic::AtomicBool,
}

impl super::vault::Vault for TestVault {
    /// 只在测试驱动之间复制数据。
    fn read(&self) -> Result<Option<Vec<u8>>, super::vault::VaultError> {
        Ok(self.value.lock().unwrap().clone())
    }

    /// 写入失败保持旧值。
    fn write(&self, data: &[u8]) -> Result<(), super::vault::VaultError> {
        if self.locked.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(super::vault::VaultError);
        }
        *self.value.lock().unwrap() = Some(data.to_vec());
        Ok(())
    }

    /// 清除失败保持旧值。
    fn remove(&self) -> Result<(), super::vault::VaultError> {
        if self.locked.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(super::vault::VaultError);
        }
        self.value.lock().unwrap().take();
        Ok(())
    }
}

/// 模拟退出后重启，恢复使用全新授权，失败的连接和存储操作不能破坏上次成功的配置。
#[tokio::test]
async fn restores_only_verified_r2_connection_and_forgets_on_disconnect() {
    use std::sync::atomic::Ordering;
    let vault = Arc::new(TestVault::default());
    let root = std::env::temp_dir().join(format!("bili-vault-{}", nonce().unwrap()));
    fs::create_dir(&root).await.unwrap();
    let path = root.join("config.json");
    let (port, requests) = serve(vec![
        listing(),
        reply("403 Forbidden", "", ""),
        listing(),
        reply("403 Forbidden", "", ""),
        listing(),
    ])
    .await;
    let restart = || {
        let mut drive = R2Drive::with_config(Arc::new(crate::config::Config::new(path.clone())));
        drive.vault = Some(vault.clone());
        drive.port.set(port).unwrap();
        drive
    };
    let first = restart();
    assert!(first.restore().await.unwrap().is_none());
    let original = config();
    let expected = super::vault::encode(&original);
    let session = first.connect(original).await.unwrap();
    first
        .set_auto_cache(&session.connection_id, true)
        .await
        .unwrap();
    let preferences: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(preferences.as_object().unwrap().len(), 1);
    assert!(preferences.get("cloud_auto_cache").is_some());
    assert!(first.connect(config()).await.is_err());
    vault.locked.store(true, Ordering::SeqCst);
    assert!(first.connect(config()).await.is_err());
    assert!(first.disconnect().await.is_err());
    assert_eq!(
        first.status().await.unwrap().connection_id,
        session.connection_id
    );
    assert!(vault.value.lock().unwrap().as_ref() == Some(&expected));
    drop(first);

    let second = restart();
    // 首次恢复鉴权失败不得清空凭据，重试与页面查询并发时只能验证一次。
    assert!(second.restore().await.is_err());
    assert!(second.status().await.is_none());
    assert!(vault.value.lock().unwrap().as_ref() == Some(&expected));
    let (a, b) = tokio::join!(second.restore(), second.restore());
    let restored = a.unwrap().unwrap();
    assert_eq!(restored.location.prefix, "目录/");
    assert_eq!(restored.location.bucket, "music");
    assert!(restored.auto_cache);
    assert_ne!(restored.connection_id, session.connection_id);
    assert_eq!(restored.connection_id, b.unwrap().unwrap().connection_id);
    assert_eq!(second.list().await.unwrap().len(), 1);
    assert_eq!(requests.await.unwrap().len(), 5);
    vault.locked.store(false, Ordering::SeqCst);
    second.disconnect().await.unwrap();
    assert!(restart().restore().await.unwrap().is_none());
    fs::remove_dir_all(root).await.unwrap();
}

/// 格式损坏的系统条目只能返回固定错误，用户可以直接清除，无需先连上云盘。
#[tokio::test]
async fn malformed_saved_record_can_be_forgotten() {
    let vault = Arc::new(TestVault::default());
    *vault.value.lock().unwrap() = Some(vec![0xff]);
    let drive = R2Drive {
        vault: Some(vault),
        ..Default::default()
    };
    assert!(drive
        .restore()
        .await
        .is_err_and(|e| e.starts_with("无法读取已保存的 R2 连接")));
    drive.disconnect().await.unwrap();
    assert!(drive.restore().await.unwrap().is_none());
}
