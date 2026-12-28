//! 创建桌面依赖，注册缓存目录、云存储分段和封面的受控本地协议与 Tauri 命令。

pub mod api;
pub mod cache;
pub mod client;
mod cloud_library;
mod cloud_media;
pub mod commands;
pub mod config;
pub mod db;
pub mod diagnostics;
pub mod downloads;
pub mod models;
pub mod parser;
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub mod playback_tray;
mod r2;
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

/// 调试构建的集成测试可从原生构建器注入回环端口，发布版不包含该入口。
#[cfg(debug_assertions)]
pub struct R2Loopback(
    /// 隔离测试进程中绑定到 127.0.0.1 的临时端口。
    pub u16,
);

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

/// 使用默认系统浏览器、正式接口和当前用户的系统凭据库组装桌面客户端。
pub fn desktop(
    builder: tauri::Builder<tauri::Wry>,
    client: BiliClient,
    cache: AudioCache,
    db: LibraryDb,
) -> tauri::Builder<tauri::Wry> {
    let api = BiliApi::new(client.clone());
    assemble_desktop(
        builder,
        client,
        cache,
        db,
        api,
        system_browser::open_bilibili,
        true,
    )
}

/// 注入回环接口和浏览器替身的桌面测试入口，禁用真实 R2 凭据读写。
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
    assemble_desktop(builder, client, cache, db, api, open_browser, false)
}

/// 组装共用桌面服务。仅正式入口允许访问系统凭据库，不能由 WebView 自行选择。
fn assemble_desktop(
    builder: tauri::Builder<tauri::Wry>,
    client: BiliClient,
    cache: AudioCache,
    db: LibraryDb,
    api: BiliApi,
    open_browser: fn() -> Result<(), String>,
    persist_r2: bool,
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
    let storage = r2::R2Drive::with_config(state.config.clone());
    let storage = if persist_r2 {
        storage.with_system_vault()
    } else {
        storage
    };
    builder
        .manage(state)
        .manage(storage)
        .register_asynchronous_uri_scheme_protocol("cloudcover", |ctx, request, responder| {
            // 图片仅按主窗口最新云存储清单中的授权标识读取，完全隔离外部图片地址。
            if ctx.webview_label() != "main" {
                responder.respond(
                    tauri::http::Response::builder()
                        .status(403)
                        .body(Vec::new())
                        .unwrap(),
                );
                return;
            }
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(app.state::<r2::R2Drive>().serve_cover(request).await);
            });
        })
        .register_asynchronous_uri_scheme_protocol(r2::PROTOCOL, |ctx, request, responder| {
            // 云盘仅向主窗口交付当前点播的本地分段，网络与文件等待不能阻塞界面线程。
            if ctx.webview_label() != "main" {
                responder.respond(
                    tauri::http::Response::builder()
                        .status(403)
                        .body(Vec::new())
                        .unwrap(),
                );
                return;
            }
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(app.state::<r2::R2Drive>().serve(request).await);
            });
        })
        .setup(move |app| {
            #[cfg(debug_assertions)]
            if let Some(port) = app.try_state::<R2Loopback>() {
                let _ = app.state::<r2::R2Drive>().port.set(port.0);
            }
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
            r2_status,
            connect_r2,
            set_cloud_auto_cache,
            disconnect_r2,
            list_r2_tracks,
            resolve_r2_audio,
            upload_r2_cached,
            begin_r2_upload,
            append_r2_upload,
            finish_r2_upload,
            abort_r2_upload,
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
