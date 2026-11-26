//! 真实B站网络链路端到端冒烟测试（默认忽略，仅在显式传 `-- --ignored` 时触网）。
//!
//! 覆盖完整主线：主页预热 -> 搜索视频 -> 补全分P详情 -> 请求playurl ->
//! 流式下载到沙箱缓存 -> 写sqlite索引 -> 二次点播免网络命中缓存。
//! 全程使用临时沙箱路径，绝不触碰用户真实的 `%APPDATA%` 或缓存目录。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use bili_music_lib::api::BiliApi;
use bili_music_lib::cache::AudioCache;
use bili_music_lib::client::{BiliClient, ClientConfig};
use bili_music_lib::db::LibraryDb;
use bili_music_lib::resolver::AudioResolver;
use bili_music_lib::session::SessionStore;

/// 构造唯一临时沙箱目录，测完清理，避免污染用户真实目录。
fn live_sandbox_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "bilimusic_live_smoke_{}_{nanos}",
        std::process::id()
    ))
}

/// 真实访问B站接口验证搜索、分P详情、音轨下载、索引入库与二次缓存命中闭环。
#[tokio::test]
#[ignore = "需要访问真实 B 站网络接口，请使用 -- --ignored 显式运行"]
async fn end_to_end_live_bilibili_playback_pipeline() {
    let root = live_sandbox_dir();
    let client = BiliClient::with_store_and_config(
        SessionStore::with_path(root.join("session.json")),
        ClientConfig::default(),
    )
    .expect("初始化 BiliClient 失败");
    let api = BiliApi::new(client.clone());
    let cache = AudioCache::with_dir(root.join("cache")).expect("初始化沙箱缓存失败");
    let db = LibraryDb::open_at(root.join("library.db")).expect("初始化沙箱数据库失败");
    let resolver = AudioResolver::new(client, api.clone(), cache.clone(), db.clone());

    // 1. 真实搜索
    let search_res = api
        .search("周杰伦 晴天", 1)
        .await
        .expect("真实搜索请求失败");
    assert!(!search_res.videos.is_empty(), "真实搜索结果不应为空");
    let candidate = search_res.videos[0].clone();
    println!(
        "[LIVE] 搜索命中 {} 条，选取首条: {} ({})",
        search_res.videos.len(),
        candidate.title,
        candidate.bvid
    );

    // 2. 真实补详情拿分P与真实cid
    let detailed = api
        .get_video_detail(&candidate.bvid)
        .await
        .expect("获取真实视频详情失败");
    assert!(!detailed.pages.is_empty(), "详情接口应至少返回一个分P");
    println!(
        "[LIVE] 详情补全成功，共 {}P，第1P cid={} 时长={}s",
        detailed.pages.len(),
        detailed.pages[0].cid,
        detailed.pages[0].duration
    );

    // 3. 首次解析：请求 playurl 并流式下载到本地沙箱缓存
    let first = resolver
        .resolve_for_playback(detailed.clone(), 0, Some(30216))
        .await
        .expect("首次解析与下载失败")
        .expect("首次解析不应被取消");
    assert!(!first.from_cache, "首次解析应来自网络下载");
    let audio_path = PathBuf::from(&first.local_path);
    let meta = std::fs::metadata(&audio_path).expect("缓存音频文件不存在");
    assert!(
        meta.len() > 1024,
        "下载的音频文件字节数过小: {}",
        meta.len()
    );
    println!(
        "[LIVE] 首次下载落盘成功: 档位={} 编码={} 大小={} bytes",
        first.quality_id,
        first.codec,
        meta.len()
    );

    // 4. 校验索引已写入沙箱 library.db
    let indexed = db
        .get_cached_tracks(cache.get_cache_dir())
        .expect("读取缓存索引失败");
    assert_eq!(indexed.len(), 1);
    assert_eq!(indexed[0].bvid, detailed.bvid);
    assert_eq!(indexed[0].cid, detailed.pages[0].cid);

    // 5. 二次解析：必须零网络直接命中本地缓存
    let second = resolver
        .resolve_for_playback(detailed, 0, Some(30216))
        .await
        .expect("二次解析失败")
        .expect("二次解析不应被取消");
    assert!(second.from_cache, "二次解析必须命中本地缓存");
    assert_eq!(second.local_path, first.local_path);
    println!("[LIVE] 二次解析秒命中本地缓存，全链路 PASS");

    let _ = std::fs::remove_dir_all(&root);
}
