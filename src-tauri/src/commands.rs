//! 暴露 Tauri 命令并编排接口、云盘、解析状态机与本地存储，模型和解析层不反向引用此模块。

use std::sync::Arc;

use tauri::{State, Window};
use tokio::sync::Mutex;

use crate::api::BiliApi;
use crate::cache::AudioCache;
use crate::client::BiliClient;
use crate::config::Config;
use crate::db::{LibraryDb, PlaylistError};
use crate::diagnostics::{self, record, Event};
use crate::downloads::Downloads;
use crate::models::{
    AccountCheck, CachedTrackItem, FavFolder, FavPage, PlayHistoryItem, PlaylistDirection,
    PlaylistSummary, ResolvedAudio, SearchResult, UserInfo, Video,
};
use crate::models::{DownloadTask, TaskAction};
use crate::r2::{CloudConnection, R2Audio, R2Config, R2Drive, R2Track};
use crate::resolver::AudioResolver;

/// 由Tauri托管的共享接口、缓存、数据库与解析器依赖。
pub struct AppState {
    /// 登录校验与最终写入串行执行，登出时等待已开始的原子替换完成。
    pub account_write: Mutex<()>,
    /// 只启动系统默认浏览器，不接收来自前端的地址、启动参数或凭据。
    pub open_browser: fn() -> Result<(), String>,
    /// 阻塞线程池和播放器共用同一个配置实例，避免不同写入任务绕过配置锁。
    pub config: Arc<Config>,
    /// 持有当前会话、限速器及相互隔离的接口与媒体客户端。
    pub client: BiliClient,
    /// 共享预热状态的只读接口。
    pub api: BiliApi,
    /// 受本地资源协议限制的音频缓存。
    pub cache: AudioCache,
    /// 本地曲库、历史和任务数据库。
    pub db: LibraryDb,
    /// 点播与后台任务共用的音轨解析器。
    pub resolver: AudioResolver,
    /// 跨窗口共享同一条串行缓存队列。
    pub downloads: Downloads,
}

/// 导出经过二次过滤的本地诊断压缩包，无法写入时返回错误。
#[tauri::command]
pub async fn export_logs() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(diagnostics::export)
        .await
        .map_err(|_| "导出日志任务中断".to_owned())?
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| format!("无法导出日志：{e}"))
}

/// 打开固定的缓存或日志目录，前端无法传递任意文件名或命令；目录异常时返回错误。
#[tauri::command]
pub fn open_local_folder(state: State<'_, AppState>, logs: bool) -> Result<(), String> {
    let path = if logs {
        diagnostics::directory().map_err(|_| "日志目录不可用")?
    } else {
        state.cache.get_cache_dir().to_owned()
    };
    #[cfg(target_os = "windows")]
    let program = "explorer.exe";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|_| "无法打开本地目录".to_owned())
}

/// 接收本地解码失败事件，无需传递路径或原始错误文本。
#[tauri::command]
pub fn report_decode_error() {
    record(Event::DecodeFailed, 0);
}

/// 读取音量、模式和上次曲目，异常配置使用安全默认值。
#[tauri::command]
pub fn load_preferences(state: State<'_, AppState>) -> crate::config::Preferences {
    state.config.load()
}

/// 把配置锁等待与文件操作交给阻塞线程池，错误信息不包含原文件内容或路径。
async fn run_config_task<T: Send + 'static>(
    state: State<'_, AppState>,
    message: &'static str,
    task: impl FnOnce(&Config) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    let config = Arc::clone(&state.config);
    tauri::async_runtime::spawn_blocking(move || task(&config))
        .await
        .map_err(|_| "本地配置操作中断，请重试")?
        .inspect_err(|_| record(Event::PreferencesFailed, 0))
        .map_err(|_| message.to_owned())
}

/// 保存已校验的播放器偏好，无法写入时返回中文提示。
#[tauri::command]
pub async fn save_preferences(
    state: State<'_, AppState>,
    preferences: crate::config::Preferences,
) -> Result<(), String> {
    run_config_task(
        state,
        "保存播放设置失败，请检查 config.json 格式及目录权限",
        move |config| config.save(preferences),
    )
    .await
}

/// 仅按已登录用户的 MID 读取本机隐藏列表，不发起额外的账号请求。
///
/// # Errors
/// MID 无效或本地配置读取失败时提示检查配置。
#[tauri::command]
pub async fn load_hidden_fav_folders(
    state: State<'_, AppState>,
    mid: i64,
) -> Result<Vec<i64>, String> {
    run_config_task(
        state,
        "读取收藏夹显示设置失败，请检查 config.json 格式及目录权限",
        move |config| config.load_hidden_fav_folders(mid),
    )
    .await
}

/// 仅更新提交时指定的 MID 在本机隐藏的收藏夹编号，空列表恢复全部显示。
///
/// # Errors
/// MID 或收藏夹编号无效、配置读写失败时返回安全的中文提示。
#[tauri::command]
pub async fn save_hidden_fav_folders(
    state: State<'_, AppState>,
    mid: i64,
    hidden_ids: Vec<i64>,
) -> Result<(), String> {
    run_config_task(
        state,
        "保存收藏夹显示设置失败，请检查 config.json 格式及目录权限",
        move |config| config.save_hidden_fav_folders(mid, hidden_ids),
    )
    .await
}

/// 最小化当前窗口。
///
/// # Errors
/// 窗口句柄操作失败时返回错误文本。
#[tauri::command]
pub async fn window_minimize(window: Window) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

/// 最大化或还原当前窗口。
///
/// # Errors
/// 窗口句柄操作失败时返回错误文本。
#[tauri::command]
pub async fn window_toggle_maximize(window: Window) -> Result<(), String> {
    if window.is_maximized().map_err(|e| e.to_string())? {
        window.unmaximize().map_err(|e| e.to_string())
    } else {
        window.maximize().map_err(|e| e.to_string())
    }
}

/// 发出与系统关闭按钮相同的关闭请求，托盘可用时由窗口事件处理后台留存。
///
/// # Errors
/// 窗口句柄操作失败时返回错误文本。
#[tauri::command]
pub async fn window_close(window: Window) -> Result<(), String> {
    window.close().map_err(|_| "无法关闭主窗口".to_owned())
}

/// 播放器已提交最后的偏好快照，直接退出应用，绕过窗口关闭时的后台留存。
#[tauri::command]
pub fn exit_app(app: tauri::AppHandle) {
    app.exit(0);
}

/// 同步当前分 P 的菜单状态并返回可用的系统入口，其他平台保持普通关闭行为。
#[tauri::command]
pub fn sync_playback_tray(
    app: tauri::AppHandle,
    playback: crate::tray_state::TrayPlayback,
) -> Option<&'static str> {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        crate::playback_tray::sync(&app, &playback)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (app, playback);
        None
    }
}

/// 查询当前窗口是否处于最大化状态。
///
/// # Errors
/// 窗口状态查询失败时返回错误文本。
#[tauri::command]
pub async fn window_is_maximized(window: Window) -> Result<bool, String> {
    window.is_maximized().map_err(|e| e.to_string())
}

/// 记录搜索关键词并返回指定页的视频搜索结果与分页信息。
///
/// # Errors
/// 网络请求失败或B站搜索接口返回异常业务码时返回错误文本。
#[tauri::command]
pub async fn search_videos(
    state: State<'_, AppState>,
    keyword: String,
    page: i32,
) -> Result<SearchResult, String> {
    let trimmed = keyword.trim();
    if !trimmed.is_empty() && page <= 1 {
        // 搜索历史是可再生提示数据，写库失败不应阻断搜索本身
        let _ = state.db.record_search(trimmed);
    }
    state
        .api
        .search(trimmed, page)
        .await
        .inspect(|_| record(Event::Search, page))
        .inspect_err(|_| record(Event::SearchFailed, page))
        .map_err(|e| e.to_string())
}

/// 补全视频详情与分P列表，供点播或分P弹窗获取真实cid与各分P时长。
///
/// # Errors
/// 网络请求失败或视频不可访问时返回错误文本。
#[tauri::command]
pub async fn get_video_detail(state: State<'_, AppState>, bvid: String) -> Result<Video, String> {
    state
        .api
        .get_video_detail(&bvid)
        .await
        .map_err(|e| e.to_string())
}

/// 解析并缓存指定分P用于立即播放；若中途被新切歌取消则返回 `None`。
///
/// # Errors
/// 分P越界、无可用音轨、下载中断或落盘失败时返回错误文本。
#[tauri::command]
pub async fn resolve_and_cache_audio(
    state: State<'_, AppState>,
    video: Video,
    page_index: usize,
    quality_id: Option<i32>,
) -> Result<Option<ResolvedAudio>, String> {
    state
        .resolver
        .resolve_for_playback(video, page_index, quality_id)
        .await
        .inspect(|result| {
            if let Some(audio) = result {
                record(
                    if audio.from_cache {
                        Event::CacheHit
                    } else {
                        Event::Downloaded
                    },
                    audio.quality_id,
                )
            }
        })
        .inspect_err(|_| record(Event::PlaybackFailed, 0))
        .map_err(|e| e.to_string())
}

/// 切歌时取消前台音频任务及 R2 分段授权，后台缓存和上传独立运行。
#[tauri::command]
pub async fn cancel_resolve_audio(
    state: State<'_, AppState>,
    drive: State<'_, R2Drive>,
) -> Result<(), String> {
    drive.cancel().await;
    state.resolver.cancel_active().await;
    Ok(())
}

/// 返回云存储连接摘要和本机针对该目录的选择，未连接时为空。
#[tauri::command]
pub async fn r2_status(drive: State<'_, R2Drive>) -> Result<Option<CloudConnection>, String> {
    Ok(drive.status().await)
}

/// 校验目标目录和凭据，读取自动缓存授权，成功后才替换内存连接。
#[tauri::command]
pub async fn connect_r2(
    drive: State<'_, R2Drive>,
    config: R2Config,
) -> Result<CloudConnection, String> {
    drive.connect(config).await
}

/// 变更本机向当前云存储目录自动上传新开播歌曲的选择。
#[tauri::command]
pub async fn set_cloud_auto_cache(
    drive: State<'_, R2Drive>,
    connection_id: String,
    enabled: bool,
) -> Result<(), String> {
    drive.set_auto_cache(&connection_id, enabled).await
}

/// 撤销当前云盘的凭据和本地播放授权，不删除远端对象。
#[tauri::command]
pub async fn disconnect_r2(drive: State<'_, R2Drive>) -> Result<(), String> {
    drive.disconnect().await;
    Ok(())
}

/// 读取所有分页中的有效音频，并更新可点播的对象清单。
#[tauri::command]
pub async fn list_r2_tracks(drive: State<'_, R2Drive>) -> Result<Vec<R2Track>, String> {
    drive.list().await
}

/// 仅允许按清单标识打开本地分段文件，切歌取消时返回空值。
#[tauri::command]
pub async fn resolve_r2_audio(
    drive: State<'_, R2Drive>,
    id: String,
) -> Result<Option<R2Audio>, String> {
    drive.resolve(&id).await
}

/// 校验索引和缓存目录后上传音频、资料及封面，自动上传额外绑定播放时的连接。
#[tauri::command]
pub async fn upload_r2_cached(
    state: State<'_, AppState>,
    drive: State<'_, R2Drive>,
    file_name: String,
    auto_connection_id: Option<String>,
) -> Result<bool, String> {
    drive
        .upload_cached(
            state.db.clone(),
            state.cache.get_cache_dir().to_owned(),
            file_name,
            auto_connection_id.as_deref(),
        )
        .await
}

/// 开始接收用户选择的音频，size 是文件选择器报告的完整字节数。
#[tauri::command]
pub async fn begin_r2_upload(
    drive: State<'_, R2Drive>,
    file_name: String,
    size: u64,
) -> Result<String, String> {
    drive.begin_upload(file_name, size).await
}

/// 只接收本次上传的二进制分片，头部提供本地上传标识和从零开始的字节偏移。
#[tauri::command]
pub async fn append_r2_upload(
    drive: State<'_, R2Drive>,
    request: tauri::ipc::Request<'_>,
) -> Result<bool, String> {
    let id = request
        .headers()
        .get("x-r2-upload")
        .and_then(|v| v.to_str().ok())
        .ok_or("缺少上传标识")?;
    let offset = request
        .headers()
        .get("x-r2-offset")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .ok_or("上传位置无效")?;
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("请选择有效的音频文件".into());
    };
    drive.append_upload(id, offset, bytes).await
}

/// 等待远端确认，返回 false 表示已存在同名对象。
#[tauri::command]
pub async fn finish_r2_upload(drive: State<'_, R2Drive>, id: String) -> Result<bool, String> {
    drive.finish_upload(&id).await
}

/// 撤销因文件读取错误而无法继续的本次上传。
#[tauri::command]
pub async fn abort_r2_upload(drive: State<'_, R2Drive>, id: String) -> Result<(), String> {
    drive.abort_upload(&id).await;
    Ok(())
}

/// 把整个合集交给持久化队列，入库失败时返回错误。
#[tauri::command]
pub async fn cache_video_pages(
    state: State<'_, AppState>,
    video: Video,
    quality_id: Option<i32>,
) -> Result<(), String> {
    state
        .downloads
        .add(video, quality_id)
        .await
        .inspect(|_| record(Event::DownloadQueued, 0))
        .map_err(|e| e.to_string())
}

/// 按入队顺序读取下载任务，查询失败时返回错误。
#[tauri::command]
pub async fn list_downloads(state: State<'_, AppState>) -> Result<Vec<DownloadTask>, String> {
    state.db.downloads().map_err(|e| e.to_string())
}

/// 暂停、继续、移除或清理完成记录；参数或存储异常返回错误。
#[tauri::command]
pub async fn control_download(
    state: State<'_, AppState>,
    action: TaskAction,
    bvid: Option<String>,
) -> Result<(), String> {
    state
        .downloads
        .control(action, bvid)
        .await
        .map_err(|e| e.to_string())
}

/// 将同步曲库操作移到阻塞线程池，命令只返回可操作的中文提示，不暴露 SQL 或磁盘路径。
async fn run_playlist_task<T: Send + 'static>(
    state: State<'_, AppState>,
    task: impl FnOnce(&LibraryDb) -> Result<T, PlaylistError> + Send + 'static,
) -> Result<T, String> {
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || task(&db))
        .await
        .map_err(|_| "歌单操作中断，请重试")?
        .map_err(|error| {
            match error {
                PlaylistError::InvalidName => "请输入 1 至 60 个字符的歌单名，不能包含控制字符",
                PlaylistError::DuplicateName => "已有同名歌单，请换个名字",
                PlaylistError::MissingPlaylist => "歌单已不存在，请刷新歌单列表",
                PlaylistError::MissingTrack => "曲目已不在歌单中，请重新打开歌单",
                PlaylistError::InvalidTrack => "曲目的分 P 信息不完整，请重新选择",
                PlaylistError::Storage => "无法读写本地歌单，请检查目录权限和磁盘空间",
            }
            .to_owned()
        })
}

/// 读取全部本机歌单摘要，无需登录，曲库不可用时返回错误。
#[tauri::command]
pub async fn list_playlists(state: State<'_, AppState>) -> Result<Vec<PlaylistSummary>, String> {
    run_playlist_task(state, LibraryDb::list_playlists).await
}

/// 按保存顺序读取歌单的单分 P 视频，歌单已删除时返回错误。
#[tauri::command]
pub async fn get_playlist_tracks(
    state: State<'_, AppState>,
    playlist_id: i64,
) -> Result<Vec<Video>, String> {
    run_playlist_task(state, move |db| db.get_playlist_tracks(playlist_id)).await
}

/// 创建空歌单或一并保存首次选曲，名称或曲目无效时整批拒绝。
#[tauri::command]
pub async fn create_playlist(
    state: State<'_, AppState>,
    name: String,
    tracks: Vec<Video>,
) -> Result<PlaylistSummary, String> {
    run_playlist_task(state, move |db| db.create_playlist(&name, &tracks)).await
}

/// 按本机标识重命名歌单，名称重复时提示改名。
#[tauri::command]
pub async fn rename_playlist(
    state: State<'_, AppState>,
    playlist_id: i64,
    name: String,
) -> Result<(), String> {
    run_playlist_task(state, move |db| db.rename_playlist(playlist_id, &name)).await
}

/// 删除本机歌单及其成员，保留缓存和历史，目标不存在时返回错误。
#[tauri::command]
pub async fn delete_playlist(state: State<'_, AppState>, playlist_id: i64) -> Result<(), String> {
    run_playlist_task(state, move |db| db.delete_playlist(playlist_id)).await
}

/// 按选择顺序追加有效分 P，返回去重后的新增数，写入失败时整批回滚。
#[tauri::command]
pub async fn add_playlist_tracks(
    state: State<'_, AppState>,
    playlist_id: i64,
    tracks: Vec<Video>,
) -> Result<usize, String> {
    run_playlist_task(state, move |db| {
        db.add_playlist_tracks(playlist_id, &tracks)
    })
    .await
}

/// 按视频与 cid 移除目标歌单内的一首曲目，找不到时返回错误。
#[tauri::command]
pub async fn remove_playlist_track(
    state: State<'_, AppState>,
    playlist_id: i64,
    bvid: String,
    cid: i64,
) -> Result<(), String> {
    run_playlist_task(state, move |db| {
        db.remove_playlist_track(playlist_id, &bvid, cid)
    })
    .await
}

/// 将指定分 P 上移或下移一位，首尾越界保持原状，目标不存在时返回错误。
#[tauri::command]
pub async fn move_playlist_track(
    state: State<'_, AppState>,
    playlist_id: i64,
    bvid: String,
    cid: i64,
    direction: PlaylistDirection,
) -> Result<(), String> {
    run_playlist_task(state, move |db| {
        db.move_playlist_track(playlist_id, &bvid, cid, direction)
    })
    .await
}

/// 把前端报告的已播放分P写入最近播放记录。
///
/// # Errors
/// 数据库写入失败时返回错误文本。
#[tauri::command]
pub async fn record_play_history(
    state: State<'_, AppState>,
    item: PlayHistoryItem,
) -> Result<(), String> {
    state
        .db
        .record_play_history(&item)
        .inspect(|_| record(Event::Playback, item.page_index))
        .map_err(|e| e.to_string())
}

/// 读取按最近播放时间倒序排列的本地记录。
///
/// # Errors
/// 数据库读取失败时返回错误文本。
#[tauri::command]
pub async fn get_play_history(state: State<'_, AppState>) -> Result<Vec<PlayHistoryItem>, String> {
    state.db.get_play_history().map_err(|e| e.to_string())
}

/// 清空播放历史，保留音频缓存和搜索历史。
///
/// # Errors
/// 数据库删除失败时返回错误文本。
#[tauri::command]
pub async fn clear_play_history(state: State<'_, AppState>) -> Result<(), String> {
    state.db.clear_play_history().map_err(|e| e.to_string())
}

/// 读取按最近搜索时间倒序排列的关键词列表。
///
/// # Errors
/// 数据库读取失败时返回错误文本。
#[tauri::command]
pub async fn get_search_history(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    state.db.get_search_history().map_err(|e| e.to_string())
}

/// 删除单条搜索历史关键词。
///
/// # Errors
/// 数据库删除失败时返回错误文本。
#[tauri::command]
pub async fn remove_search_history(
    state: State<'_, AppState>,
    keyword: String,
) -> Result<bool, String> {
    state
        .db
        .remove_search_history(&keyword)
        .map_err(|e| e.to_string())
}

/// 清空关键词历史，保留播放记录与缓存。
///
/// # Errors
/// 数据库删除失败时返回错误文本。
#[tauri::command]
pub async fn clear_search_history(state: State<'_, AppState>) -> Result<(), String> {
    state.db.clear_search_history().map_err(|e| e.to_string())
}

/// 读取本地缓存索引，先与缓存目录实际文件对账，自动裁剪已被手动删掉的记录。
///
/// # Errors
/// 数据库读取失败时返回错误文本。
#[tauri::command]
pub async fn get_cached_tracks(state: State<'_, AppState>) -> Result<Vec<CachedTrackItem>, String> {
    let alive = state.cache.list_audio_file_names();
    let _ = state.db.prune_cached_tracks(&alive);
    state
        .db
        .get_cached_tracks(state.cache.get_cache_dir())
        .map_err(|e| e.to_string())
}

/// 删除单条缓存：严格先删音频文件再删索引，避免文件被占用时产生孤儿文件。
///
/// # Errors
/// 文件名非法、文件正被播放器占用或索引删除失败时返回错误文本。
#[tauri::command]
pub async fn delete_cached_track(
    state: State<'_, AppState>,
    file_name: String,
) -> Result<bool, String> {
    state
        .cache
        .remove_file(&file_name)
        .map_err(|e| e.to_string())?;
    state
        .db
        .delete_cached_track(&file_name)
        .map_err(|e| e.to_string())
}

/// 清空本地音频缓存并对账索引，返回实际删除的文件数。
///
/// # Errors
/// 索引对账失败时返回错误文本。
#[tauri::command]
pub async fn clear_audio_cache(state: State<'_, AppState>) -> Result<usize, String> {
    state
        .downloads
        .control(TaskAction::PauseAll, None)
        .await
        .map_err(|e| e.to_string())?;
    let removed = state.cache.clear_all();
    let alive = state.cache.list_audio_file_names();
    state
        .db
        .prune_cached_tracks(&alive)
        .map_err(|e| e.to_string())?;
    Ok(removed)
}

/// 检测本地会话和官网登录状态，无会话时跳过网络请求。
///
/// # Errors
/// 接口请求异常时返回错误文本；未挂载凭据时直接返回未登录态。
#[tauri::command]
pub async fn get_user_info(state: State<'_, AppState>) -> Result<AccountCheck, String> {
    state
        .api
        .check_account()
        .await
        .map_err(|_| "暂时无法检测账号状态，请检查网络后重试".into())
}

/// 把 B 站首页交给系统默认浏览器，返回成功只代表系统接受了请求，不会读取或更新会话。
///
/// # Errors
/// 未配置默认浏览器、启动失败或无法及时确认时提示用户手动打开官网。
#[tauri::command]
pub async fn open_bilibili(state: State<'_, AppState>) -> Result<(), String> {
    crate::system_browser::request_open(state.open_browser).await
}

/// 先通过独立会话请求 `/nav`，成功后才替换当前凭据。
///
/// # Errors
/// Cookie为空、缺少 `SESSDATA`、账号未登录或网络校验失败时返回错误文本。
#[tauri::command]
pub async fn save_cookie(
    state: State<'_, AppState>,
    cookie_str: String,
) -> Result<UserInfo, String> {
    if cookie_str.trim().is_empty() {
        return Err("Cookie 内容不能为空".to_string());
    }

    let _guard = state
        .account_write
        .try_lock()
        .map_err(|_| "已有账号操作正在进行")?;
    let login = state
        .api
        .verify_login(&cookie_str)
        .await
        .map_err(|e| e.to_string())?;
    login
        .commit()
        .await
        .inspect(|_| record(Event::Login, 0))
        .map_err(|_| "保存登录会话失败，请检查目录权限和磁盘空间".into())
}

/// 登出：清除内存与磁盘 `session.json`，若删除失败则如实向界面报错。
///
/// # Errors
/// 本地会话文件无法删除时返回错误文本。
#[tauri::command]
pub async fn logout(state: State<'_, AppState>) -> Result<(), String> {
    let _guard = state.account_write.lock().await;
    state
        .client
        .clear_cookie()
        .await
        .inspect(|_| record(Event::Logout, 0))
        .map_err(|_| "无法删除本地会话，请检查文件权限或占用情况".into())
}

/// 获取 `session.json` 的完整路径，供账号弹窗向用户明示。
#[tauri::command]
pub async fn get_session_path(state: State<'_, AppState>) -> Result<String, String> {
    Ok(state.client.session_file_path())
}

/// 获取当前登录用户的收藏夹列表。
///
/// # Errors
/// 查询用户信息或收藏夹列表失败时返回错误文本。
#[tauri::command]
pub async fn get_user_fav_folders(state: State<'_, AppState>) -> Result<Vec<FavFolder>, String> {
    if !state.client.has_cookie().await {
        return Ok(Vec::new());
    }
    let user = state.api.get_user_info().await.map_err(|e| e.to_string())?;
    if !user.is_login || user.mid == 0 {
        return Ok(Vec::new());
    }
    state
        .api
        .get_fav_folders(user.mid)
        .await
        .map_err(|e| e.to_string())
}

/// 获取指定收藏夹内的一页视频列表与翻页标记。
///
/// # Errors
/// 网络请求失败或收藏夹不可访问时返回错误文本。
#[tauri::command]
pub async fn get_fav_resources(
    state: State<'_, AppState>,
    media_id: i64,
    page: i32,
) -> Result<FavPage, String> {
    state
        .api
        .get_fav_resources(media_id, page)
        .await
        .map_err(|e| e.to_string())
}
