//! 在Windows真实WebView中点播隔离曲库的本地测试音频，不访问用户会话、不下载音乐。
#![cfg(target_os = "windows")]
use bili_music_lib::{
    cache::AudioCache,
    client::{BiliClient, ClientConfig},
    config,
    db::LibraryDb,
    desktop,
    models::CachedTrackItem,
    session::SessionStore,
};
use std::{
    fs,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// 使用生产前端点播第二P，必须在播放推进后看到暂停按钮、正确的历史和已保存的分P位置。
#[test]
#[ignore = "需Windows图形桌面、已构建的dist和至少4秒的本地测试音频"]
fn plays_local_asset_in_webview() {
    // WebView2可能在事件循环返回后继续持有应用状态。让子进程运行桌面，
    // 父进程等所有文件句柄随子进程释放后再清理自己创建的唯一沙箱。
    if let Some(dir) = std::env::var_os("BILIMUSIC_WEBVIEW_SANDBOX") {
        return exercise(std::path::PathBuf::from(dir));
    }
    let root = std::env::temp_dir().join(format!(
        "bili_webview_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env("BILIMUSIC_WEBVIEW_SANDBOX", &root)
        .args([
            "--ignored",
            "--exact",
            "plays_local_asset_in_webview",
            "--nocapture",
        ])
        .status()
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(status.success(), "隔离桌面进程未通过验收");
}

/// 在子进程中构造独立会话与曲库，验证播放进度、历史及配置。
fn exercise(root: std::path::PathBuf) {
    let fixture = std::env::var_os("BILIMUSIC_TEST_M4A").expect("请指定本地生成的测试音频");
    let db = LibraryDb::open_at(root.join("library.db")).unwrap();
    let cache = AudioCache::with_dir(root.join("Cache")).unwrap();
    let path = cache.path_for("BVfixture", 102, 30216, "mp4a.40.2");
    let bytes = fs::copy(fixture, &path).unwrap();
    db.record_cache_index(&CachedTrackItem {
        file_name: path.file_name().unwrap().to_string_lossy().into_owned(),
        file_path: String::new(),
        bvid: "BVfixture".into(),
        cid: 102,
        page_index: 2,
        title: "本地测试音频".into(),
        part: "第二首".into(),
        artist: String::new(),
        cover: String::new(),
        duration: 6,
        quality_id: 30216,
        codec: "mp4a.40.2".into(),
        bandwidth: 64000,
        size_bytes: bytes as i64,
        cached_at: 0,
    })
    .unwrap();
    let client = BiliClient::with_store_and_config(
        SessionStore::with_path(root.join("session.json")),
        ClientConfig {
            warmup_url: "http://127.0.0.1:0".into(),
            max_retries: 1,
            ..Default::default()
        },
    )
    .unwrap();
    let builder=tauri::Builder::default().any_thread().on_page_load(|webview,payload|{
        if payload.event()==tauri::webview::PageLoadEvent::Finished{
            // 通过用户可见控件驱动真实Vue界面，等待进度后再暂停并触发配置保存。
            webview.eval(r#"
              (async()=>{
                const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms));
                const button=text=>Array.from(document.querySelectorAll('button')).find(b=>b.textContent.includes(text));
                for(let i=0;i<50&&!button('本地缓存');i++)await wait(100);
                button('本地缓存').click();
                for(let i=0;i<50&&!document.querySelector('[title="加入播放队列"]');i++)await wait(100);
                document.querySelector('[title="加入播放队列"]').closest('.grid').dispatchEvent(new MouseEvent('dblclick',{bubbles:true}));
                for(let i=0;i<80;i++){
                    await wait(100);
                    const pause=document.querySelector('button[title="暂停"]');
                    if(pause&&document.body.innerText.includes('00:01')){
                        pause.click();
                        await wait(700);
                        await window.__TAURI_INTERNALS__.invoke('window_close');
                        return;
                    }
                }
              })()
            "#).unwrap();
        }
    });
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "com.bilimusic.desktop.smoke".into();
    context.config_mut().app.windows[0].title = "BiliMusic 本地播放测试".into();
    let app = desktop(builder, client, cache, db.clone())
        .build(context)
        .unwrap();
    let handle = app.handle().clone();
    // 即便前端加载失败也让测试在有限时间内退出，以非零退出码标记超时。
    let watchdog = tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(25)).await;
        handle.exit(2);
    });
    let code = app.run_return(|_, _| {});
    watchdog.abort();
    let history = db.get_play_history().unwrap();
    let prefs = config::Config::new(root.join("config.json")).load();
    assert_eq!(
        code,
        0,
        "未在限定时间内观察到播放进度，历史记录数为{}",
        history.len()
    );
    assert_eq!(history.len(), 1);
    assert_eq!((history[0].cid, history[0].page_index), (102, 2));
    assert_eq!(prefs.last_cid, 102);
    assert!(prefs.last_position_ms >= 1000);
}
