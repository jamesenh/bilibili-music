//! 在 Windows 真实 WebView 验证离线点播、快捷键、托盘隐藏与恢复，不访问用户会话。
#![cfg(target_os = "windows")]

use std::{
    fs,
    sync::mpsc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tauri::{webview::PageLoadEvent, Emitter, Listener, Manager};

use bili_music_lib::{
    api::BiliApi,
    cache::AudioCache,
    client::{BiliClient, ClientConfig},
    config,
    db::LibraryDb,
    desktop_with_services,
    models::CachedTrackItem,
    playback_tray::show_main_window,
    session::SessionStore,
};

/// 通过真实控件和键盘事件驱动生产前端，只把固定步骤名发回 Rust，避免外泄页面内容。
const DRIVE_PLAYER: &str = r#"
    (async () => {
        let step = '打开本地缓存';
        const ipc = window.__TAURI_INTERNALS__;
        /** 每步等待 Vue 和音频事件更新，隐藏窗口时 WebView2 可能降低定时器频率。 */
        async function until(label, find) {
            step = label;
            const deadline = performance.now() + 8000;
            while (performance.now() < deadline) {
                const result = find();
                if (result) return result;
                await new Promise(resolve => setTimeout(resolve, 50));
            }
            throw new Error(label);
        }
        /** 模拟真实的可取消按键，由调用方确认输入框里的按键没有被消费。 */
        const press = (key, code, target = document.body) => target.dispatchEvent(
            new KeyboardEvent('keydown', { key, code, bubbles: true, cancelable: true }));
        /** 仅在实际播放时匹配暂停按钮。 */
        const playing = () => document.querySelector('button[title="暂停"]');
        /** 仅在暂停后匹配播放按钮，排除缓冲中的状态。 */
        const paused = () => document.querySelector('button[title="播放"]');
        try {
            (await until(step, () => [...document.querySelectorAll('button')]
                .find(button => button.textContent.includes('本地缓存')))).click();
            const row = await until('读取缓存曲目', () =>
                document.querySelector('[title="加入播放队列"]')?.closest('.grid'));
            row.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
            (await until('第二首播放到一秒', () => document.body.innerText.includes('00:01') &&
                document.querySelector('.song-name')?.innerText.includes('第二首') && playing())).click();
            await until('点击暂停', paused);
            await until('托盘快照已被桌面接收', () =>
                document.querySelector('button[title*="隐藏到系统托盘"]'));
            if (navigator.mediaSession && window.MediaMetadata) {
                await until('媒体面板显示当前分 P 和暂停状态', () =>
                    navigator.mediaSession.metadata?.title === '第二首' &&
                    navigator.mediaSession.playbackState === 'paused');
            }
            step = '最小窗口底栏控件互不重叠';
            const rects = [...document.querySelectorAll('.player .tools button, .tools input, .tools select')]
                .map(item => item.getBoundingClientRect());
            if (rects.length < 5 || rects.some((rect, i) => rect.width <= 0 || rect.left < 0 ||
                rect.right > innerWidth || (i && rects[i - 1].right > rect.left))) throw new Error(step);

            step = '搜索输入框保留字母键';
            const search = document.querySelector('header input');
            search.focus();
            if (!press('k', 'KeyK', search)) throw new Error(step);
            search.blur();
            press('?', 'Slash');
            await until('打开按键帮助', () => document.querySelector('#shortcuts-heading'));
            step = '帮助弹窗保留播放键';
            if (!press('k', 'KeyK') || !paused()) throw new Error(step);
            step = '快捷键帮助未被截断';
            const help = document.querySelector('#shortcuts-heading').closest('dialog');
            if (help.scrollWidth > help.clientWidth || help.scrollHeight > help.clientHeight) throw new Error(step);
            document.querySelector('[aria-label="关闭快捷键帮助"]').click();
            await until('关闭按键帮助', () => !document.querySelector('#shortcuts-heading'));
            const timer = document.querySelector('button[title="定时暂停"]');
            timer.click();
            (await until('打开定时暂停', () => document.querySelector('.minutes button'))).click();
            await until('定时已启用', () => timer.getAttribute('aria-pressed') === 'true');
            timer.click();
            (await until('显示剩余时间', () => document.querySelector('[role="timer"]') &&
                document.querySelector('[aria-labelledby="timer-heading"] .cancel'))).click();
            await until('取消定时暂停', () => timer.getAttribute('aria-pressed') === 'false');
            press('ArrowDown', 'ArrowDown');
            await until('音量降低 5%', () =>
                document.querySelector('input[aria-label="音量"]').valueAsNumber === 0.75);
            press('k', 'KeyK');
            await until('K 键恢复播放', playing);
            press(' ', 'Space');
            await until('空格键暂停', paused);

            step = '请求关闭主窗口';
            await ipc.invoke('window_close');
            await ipc.invoke('plugin:event|emit', { event: 'probe-close', payload: null });
            await until('托盘在后台恢复播放', playing);
            await ipc.invoke('plugin:event|emit', { event: 'probe-playing', payload: null });
            await until('托盘暂停并还原窗口', paused);
            // 立即退出，最后一次音量变更必须由退出流程保存，不能依赖定时写入。
            press('ArrowDown', 'ArrowDown');
            step = null;
        } finally {
            await ipc.invoke('plugin:event|emit', { event: 'probe-finished', payload: step });
        }
    })()
"#;

/// 使用生产前端点播第二 P，验证快捷键、后台播放、恢复窗口及真正退出后保存的位置。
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

/// 等待系统执行异步关闭消息，只有托盘仍在且主窗口确实隐藏后才发出恢复播放事件。
async fn resume_in_background(handle: tauri::AppHandle) {
    let Some(window) = handle.get_webview_window("main") else {
        handle.exit(3);
        return;
    };
    for _ in 0..100 {
        if matches!(window.is_visible(), Ok(false)) && handle.tray_by_id("player").is_some() {
            handle
                .emit_to("main", "playback-control", "toggle")
                .unwrap();
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    handle.exit(3);
}

/// 在子进程中构造独立会话与曲库，验证播放进度、历史、窗口和配置。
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
    let api = BiliApi::with_base_url(client.clone(), "http://127.0.0.1:0");
    let builder = tauri::Builder::default()
        .any_thread()
        .on_page_load(|webview, payload| {
            if webview.label() == "main" && payload.event() == PageLoadEvent::Finished {
                webview.eval(DRIVE_PLAYER).unwrap();
            }
        });
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "com.bilimusic.desktop.smoke".into();
    context.config_mut().app.windows[0].title = "BiliMusic 本地播放测试".into();
    // 最小尺寸最容易暴露新增底栏按钮挤压滑轨或快捷键帮助被裁切的问题。
    context.config_mut().app.windows[0].width = 900.0;
    context.config_mut().app.windows[0].height = 600.0;
    let app = desktop_with_services(builder, client, cache, db.clone(), api, || {
        Err("测试期间禁止打开系统浏览器".into())
    })
    .build(context)
    .unwrap();
    let handle = app.handle().clone();
    app.once("probe-close", move |_| {
        tauri::async_runtime::spawn(resume_in_background(handle));
    });
    let handle = app.handle().clone();
    app.once("probe-playing", move |_| {
        show_main_window(&handle).unwrap();
        handle
            .emit_to("main", "playback-control", "toggle")
            .unwrap();
    });
    let (sent, received) = mpsc::channel();
    let handle = app.handle().clone();
    app.once("probe-finished", move |event| {
        let window = handle.get_webview_window("main").unwrap();
        sent.send((event.payload().to_owned(), window.is_visible().unwrap()))
            .unwrap();
        handle.emit_to("main", "playback-control", "quit").unwrap();
    });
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
        "桌面验收失败（2 为超时，3 为托盘隐藏失败），历史记录数为{}",
        history.len()
    );
    let (step, visible) = received.try_recv().expect("完成托盘验收前应用意外退出");
    assert_eq!(step, "null", "桌面播放失败步骤为 {step}");
    assert!(visible, "托盘没有恢复主窗口");
    assert_eq!(prefs.volume, 70, "未在退出前保存最后一次音量调整");
    assert_eq!(history.len(), 1);
    assert_eq!((history[0].cid, history[0].page_index), (102, 2));
    assert_eq!(prefs.last_cid, 102);
    assert!(prefs.last_position_ms >= 1000);
}
