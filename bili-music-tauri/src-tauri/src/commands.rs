//! 暴露Tauri命令并编排接口、解析状态机与本地存储，模型和解析层不反向引用此模块。

use tauri::{State, Window};

use crate::api::BiliApi;
use crate::cache::AudioCache;
use crate::client::BiliClient;
use crate::db::LibraryDb;
use crate::models::{
    CachedTrackItem, FavFolder, FavPage, PlayHistoryItem, ResolvedAudio, SearchResult, UserInfo,
    Video,
};
use crate::resolver::AudioResolver;

/// 由Tauri托管的共享接口、缓存、数据库与解析器依赖。
pub struct AppState {
    pub client: BiliClient,
    pub api: BiliApi,
    pub cache: AudioCache,
    pub db: LibraryDb,
    pub resolver: AudioResolver,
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

/// 关闭当前窗口。
///
/// # Errors
/// 窗口句柄操作失败时返回错误文本。
#[tauri::command]
pub async fn window_close(window: Window) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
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
        .map_err(|e| e.to_string())
}

/// 主动取消当前正在进行的音频解析或下载任务。
#[tauri::command]
pub async fn cancel_resolve_audio(state: State<'_, AppState>) -> Result<(), String> {
    state.resolver.cancel_active().await;
    Ok(())
}

/// 一键顺序缓存视频的全部（或缺失）分P，返回本次成功缓存的分P数量。
///
/// # Errors
/// 补全视频详情失败或全部分P均无法缓存时返回错误文本。
#[tauri::command]
pub async fn cache_video_pages(
    state: State<'_, AppState>,
    video: Video,
    quality_id: Option<i32>,
) -> Result<usize, String> {
    let detailed = if video.pages.is_empty() {
        state
            .api
            .get_video_detail(&video.bvid)
            .await
            .map_err(|e| e.to_string())?
    } else {
        video
    };

    if detailed.pages.is_empty() {
        return Err("该视频没有可缓存的分P".to_string());
    }

    let mut succeeded = 0usize;
    let mut last_err: Option<String> = None;

    for idx in 0..detailed.pages.len() {
        match state
            .resolver
            .cache_page_background(detailed.clone(), idx, quality_id)
            .await
        {
            Ok(_) => succeeded += 1,
            Err(e) => last_err = Some(e.to_string()),
        }
    }

    if succeeded == 0 {
        Err(last_err.unwrap_or_else(|| "缓存合集失败".to_string()))
    } else {
        Ok(succeeded)
    }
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
    let removed = state.cache.clear_all();
    let alive = state.cache.list_audio_file_names();
    state
        .db
        .prune_cached_tracks(&alive)
        .map_err(|e| e.to_string())?;
    Ok(removed)
}

/// 获取当前账号登录信息。
///
/// # Errors
/// 接口请求异常时返回错误文本；未挂载凭据时直接返回未登录态。
#[tauri::command]
pub async fn get_user_info(state: State<'_, AppState>) -> Result<UserInfo, String> {
    if !state.client.has_cookie().await {
        return Ok(UserInfo {
            is_login: false,
            uname: String::new(),
            mid: 0,
            avatar: String::new(),
        });
    }

    state.api.get_user_info().await.map_err(|e| e.to_string())
}

/// 保存Cookie并立即调用 `/nav` 校验登录有效性，无效时清理凭据。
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

    state
        .client
        .set_cookie(cookie_str.clone(), String::new(), 0)
        .await
        .map_err(|e| e.to_string())?;

    match state.api.get_user_info().await {
        Ok(info) if info.is_login => {
            state
                .client
                .set_cookie(cookie_str, info.uname.clone(), info.mid)
                .await
                .map_err(|e| e.to_string())?;
            Ok(info)
        }
        Ok(_) => {
            let _ = state.client.clear_cookie().await;
            Err("凭据无效或已过期，请重新获取完整 Cookie".to_string())
        }
        Err(e) => {
            let _ = state.client.clear_cookie().await;
            Err(format!("验证账号状态失败: {e}"))
        }
    }
}

/// 登出：清除内存与磁盘 `session.json`，若删除失败则如实向界面报错。
///
/// # Errors
/// 本地会话文件无法删除时返回错误文本。
#[tauri::command]
pub async fn logout(state: State<'_, AppState>) -> Result<(), String> {
    state.client.clear_cookie().await.map_err(|e| e.to_string())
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
