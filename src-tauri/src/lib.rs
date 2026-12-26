//! 创建桌面应用依赖、授权本地音频asset目录并注册全部Tauri命令。

pub mod api;
pub mod cache;
pub mod client;
pub mod commands;
pub mod config;
pub mod db;
pub mod diagnostics;
pub mod downloads;
pub mod models;
pub mod parser;
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub mod playback_tray;
pub mod resolver;
pub mod session;
pub mod system_browser;
pub mod tray_state;

use api::BiliApi;
use cache::AudioCache;
use client::BiliClient;
use commands::*;
use db::LibraryDb;
use resolver::AudioResolver;
use tauri::Manager;

/// 初始化依赖、授权本地音频缓存目录给asset协议、启动预热并运行Tauri事件循环。
///
/// # Panics
/// 客户端、缓存、数据库初始化失败或桌面事件循环无法启动时终止进程。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let client = BiliClient::new().expect("Failed to create BiliClient");
    let cache = AudioCache::new().expect("Failed to initialize AudioCache");
    let db = LibraryDb::new().expect("Failed to initialize LibraryDb");
    diagnostics::init(&config::Config::new(db.path().with_file_name("config.json")).log_level());
    let app = desktop(tauri::Builder::default(), client, cache, db)
        .build(tauri::generate_context!())
        .expect("桌面客户端启动失败");
    #[cfg(target_os = "macos")]
    app.run(playback_tray::handle_macos_event);
    #[cfg(not(target_os = "macos"))]
    app.run(|_, _| {});
}

/// 使用默认系统浏览器和正式接口组装桌面客户端。
pub fn desktop(
    builder: tauri::Builder<tauri::Wry>,
    client: BiliClient,
    cache: AudioCache,
    db: LibraryDb,
) -> tauri::Builder<tauri::Wry> {
    let api = BiliApi::new(client.clone());
    desktop_with_services(
        builder,
        client,
        cache,
        db,
        api,
        system_browser::open_bilibili,
    )
}

/// 组装桌面命令，允许测试传入同一客户端构造的回环接口和浏览器替身，避免访问真实账号。
///
/// # Panics
/// 无法从曲库恢复下载队列时终止启动。
pub fn desktop_with_services(
    builder: tauri::Builder<tauri::Wry>,
    client: BiliClient,
    cache: AudioCache,
    db: LibraryDb,
    api: BiliApi,
    open_browser: fn() -> Result<(), String>,
) -> tauri::Builder<tauri::Wry> {
    let config = config::Config::new(db.path().with_file_name("config.json"));
    let db = db.with_history_limit(config.history_limit());
    let resolver = AudioResolver::new(client.clone(), api.clone(), cache.clone(), db.clone());

    let cache_dir = cache.get_cache_dir().to_path_buf();
    let warmup_client = client.clone();

    let (downloads, worker) = downloads::Downloads::new(db.clone(), api.clone(), resolver.clone())
        .expect("初始化下载队列失败");
    let state = AppState {
        account_write: tokio::sync::Mutex::new(()),
        open_browser,
        config: config.into(),
        downloads,
        client,
        api,
        cache,
        db,
        resolver,
    };

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let builder = builder.on_window_event(playback_tray::handle_window);
    builder
        .manage(state)
        .setup(move |app| {
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            if playback_tray::install(app.handle()).is_err() {
                eprintln!("系统播放菜单不可用，关闭窗口将直接退出");
            }
            // 运行时把实际音频缓存根目录授权给 asset:// 协议，确保本地音频播放不受平台路径差异影响
            if let Err(err) = app.asset_protocol_scope().allow_directory(&cache_dir, true) {
                eprintln!("授权本地音频缓存目录到 asset 协议失败: {err}");
            }

            tauri::async_runtime::spawn(worker.run());
            // 异步触发首次主页预热；首个业务请求会自动等待本次预热结束
            tauri::async_runtime::spawn(async move {
                let _ = warmup_client.warm_up(false).await;
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            window_minimize,
            window_toggle_maximize,
            window_close,
            exit_app,
            sync_playback_tray,
            window_is_maximized,
            search_videos,
            get_video_detail,
            resolve_and_cache_audio,
            cancel_resolve_audio,
            cache_video_pages,
            list_downloads,
            export_logs,
            open_local_folder,
            report_decode_error,
            load_preferences,
            save_preferences,
            load_hidden_fav_folders,
            save_hidden_fav_folders,
            control_download,
            list_playlists,
            get_playlist_tracks,
            create_playlist,
            rename_playlist,
            delete_playlist,
            add_playlist_tracks,
            remove_playlist_track,
            move_playlist_track,
            record_play_history,
            get_play_history,
            clear_play_history,
            get_search_history,
            remove_search_history,
            clear_search_history,
            get_cached_tracks,
            delete_cached_track,
            clear_audio_cache,
            get_user_info,
            open_bilibili,
            save_cookie,
            logout,
            get_session_path,
            get_user_fav_folders,
            get_fav_resources
        ])
}
