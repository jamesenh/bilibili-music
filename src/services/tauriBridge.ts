/** 集中封装 Tauri 命令调用边界；浏览器预览环境回退到演示数据。 */
import { invoke } from '@tauri-apps/api/core'
import type {
  DownloadTask, TaskAction, Preferences,
  Video,
  SearchResult,
  ResolvedAudio,
  PlayHistoryItem,
  CachedTrackItem,
  FavFolder,
  FavPage,
  UserInfo,
} from '@/types/music'
import { MOCK_VIDEOS } from '@/stores/mockData'

/** 判断当前是否运行在 Tauri 桌面容器内。 */
export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

/** 导出固定范围的日志到系统下载目录，返回绝对路径。 */
export async function apiExportLogs(): Promise<string> {
  return invoke<string>('export_logs')
}

/** 通过固定选项打开日志或缓存目录。 */
export async function apiOpenLocalFolder(logs: boolean): Promise<void> {
  await invoke('open_local_folder', { logs })
}

/** 仅报告失败事件，不传递媒体路径。 */
export async function apiReportDecodeError(): Promise<void> {
  if (isTauri()) await invoke('report_decode_error')
}

/** 只从桌面容器读取偏好，浏览器无配置时返回空值。 */
export async function apiLoadPreferences(): Promise<Preferences | null> {
  return isTauri() ? invoke<Preferences>('load_preferences') : null
}

/** 将播放器负责的设置增量合并到原配置。 */
export async function apiSavePreferences(preferences: Preferences): Promise<void> {
  if (isTauri()) await invoke('save_preferences', { preferences })
}

/** 最小化桌面窗口。 */
export async function apiWindowMinimize(): Promise<void> {
  if (isTauri()) {
    await invoke('window_minimize')
  }
}

/** 最大化或还原桌面窗口。 */
export async function apiWindowToggleMaximize(): Promise<void> {
  if (isTauri()) {
    await invoke('window_toggle_maximize')
  }
}

/** 关闭桌面窗口。 */
export async function apiWindowClose(): Promise<void> {
  if (isTauri()) {
    await invoke('window_close')
  }
}

/** 查询当前窗口是否最大化。 */
export async function apiWindowIsMaximized(): Promise<boolean> {
  if (isTauri()) {
    return await invoke<boolean>('window_is_maximized')
  }
  return false
}

/** 搜索视频并返回当前页与分页信息。 */
export async function apiSearch(keyword: string, page = 1): Promise<SearchResult> {
  if (isTauri()) {
    return await invoke<SearchResult>('search_videos', { keyword, page })
  }
  await new Promise((r) => setTimeout(r, 150))
  const q = keyword.trim().toLowerCase()
  const filtered = q
    ? MOCK_VIDEOS.filter(
        (v) => v.title.toLowerCase().includes(q) || v.ownerName.toLowerCase().includes(q)
      )
    : MOCK_VIDEOS
  return {
    videos: filtered,
    page,
    totalPages: 1,
    total: filtered.length,
  }
}

/** 获取视频详情并补全分P列表。 */
export async function apiGetVideoDetail(bvid: string): Promise<Video> {
  if (isTauri()) {
    return await invoke<Video>('get_video_detail', { bvid })
  }
  const found = MOCK_VIDEOS.find((v) => v.bvid === bvid)
  return found ?? MOCK_VIDEOS[0]
}

/**
 * 解析并缓存指定分P音频，返回本地路径及实际音质；
 * 若中途被新的切歌请求取消则返回 null。
 */
export async function apiResolveAudio(
  video: Video,
  pageIndex: number,
  qualityId: number | null
): Promise<ResolvedAudio | null> {
  if (isTauri()) {
    return await invoke<ResolvedAudio | null>('resolve_and_cache_audio', {
      video,
      pageIndex,
      qualityId,
    })
  }
  return null
}

/** 主动取消后端正在进行的音频解析或下载任务。 */
export async function apiCancelResolveAudio(): Promise<void> {
  if (isTauri()) {
    await invoke('cancel_resolve_audio')
  }
}

/** 加入持久化队列，命令只等待入库。 */
export async function apiCacheVideoPages(video: Video, qualityId: number | null): Promise<void> {
  if (isTauri()) await invoke('cache_video_pages', { video, qualityId })
}

/** 读取任务进度，浏览器预览不触发后台下载。 */
export async function apiDownloads(): Promise<DownloadTask[]> {
  return isTauri() ? invoke<DownloadTask[]>('list_downloads') : []
}

/** 调整后台下载任务，批量操作无需传入视频编号。 */
export async function apiControlDownload(action: TaskAction, bvid?: string): Promise<void> {
  if (isTauri()) await invoke('control_download', { action, bvid })
}

/** 获取最近播放历史。 */
export async function apiGetHistory(): Promise<PlayHistoryItem[]> {
  if (isTauri()) {
    return await invoke<PlayHistoryItem[]>('get_play_history')
  }
  return []
}

/** 记录播放历史。 */
export async function apiRecordHistory(item: PlayHistoryItem): Promise<void> {
  if (isTauri()) {
    await invoke('record_play_history', { item })
  }
}

/** 清空播放历史。 */
export async function apiClearPlayHistory(): Promise<void> {
  if (isTauri()) {
    await invoke('clear_play_history')
  }
}

/** 获取本地缓存曲目列表（后端已先与磁盘文件对账）。 */
export async function apiGetCachedTracks(): Promise<CachedTrackItem[]> {
  if (isTauri()) {
    return await invoke<CachedTrackItem[]>('get_cached_tracks')
  }
  return []
}

/** 删除单条本地缓存（先删音频文件再删索引）。 */
export async function apiDeleteCachedTrack(fileName: string): Promise<boolean> {
  if (isTauri()) {
    return await invoke<boolean>('delete_cached_track', { fileName })
  }
  return true
}

/** 清空本地音频缓存，返回实际删除的文件数。 */
export async function apiClearAudioCache(): Promise<number> {
  if (isTauri()) {
    return await invoke<number>('clear_audio_cache')
  }
  return 0
}

/** 获取持久化的搜索历史关键词。 */
export async function apiGetSearchHistory(): Promise<string[]> {
  if (isTauri()) {
    return await invoke<string[]>('get_search_history')
  }
  return ['周杰伦 经典合集', 'Only My Railgun', '告白气球', '富士山下']
}

/** 删除单条持久化搜索历史。 */
export async function apiRemoveSearchHistory(keyword: string): Promise<boolean> {
  if (isTauri()) {
    return await invoke<boolean>('remove_search_history', { keyword })
  }
  return true
}

/** 清空全部持久化搜索历史。 */
export async function apiClearSearchHistory(): Promise<void> {
  if (isTauri()) {
    await invoke('clear_search_history')
  }
}

/** 获取当前账号登录信息。 */
export async function apiGetUserInfo(): Promise<UserInfo> {
  if (isTauri()) {
    return await invoke<UserInfo>('get_user_info')
  }
  return {
    isLogin: false,
    uname: '',
    mid: 0,
    avatar: '',
  }
}

/** 保存用户 Cookie 并返回经 `/nav` 校验后的账号信息。 */
export async function apiSaveCookie(cookieStr: string): Promise<UserInfo> {
  if (isTauri()) {
    return await invoke<UserInfo>('save_cookie', { cookieStr })
  }
  return {
    isLogin: true,
    uname: '网页端演示用户',
    mid: 10001,
    avatar: '',
  }
}

/** 退出登录并删除本地 `session.json`。 */
export async function apiLogout(): Promise<void> {
  if (isTauri()) {
    await invoke('logout')
  }
}

/** 获取本地会话文件的完整存储路径，供界面明示。 */
export async function apiGetSessionPath(): Promise<string> {
  if (isTauri()) {
    return await invoke<string>('get_session_path')
  }
  return '%APPDATA%\\BiliMusic\\session.json'
}

/** 获取当前登录用户的收藏夹列表。 */
export async function apiGetUserFavFolders(): Promise<FavFolder[]> {
  if (isTauri()) {
    return await invoke<FavFolder[]>('get_user_fav_folders')
  }
  return [
    { id: 101, title: '最爱听的ACG/燃曲', mediaCount: 18, isPrivate: false },
    { id: 102, title: '粤语老歌金曲精选', mediaCount: 42, isPrivate: true },
  ]
}

/** 获取指定收藏夹内的一页视频及翻页标记。 */
export async function apiGetFavResources(mediaId: number, page = 1): Promise<FavPage> {
  if (isTauri()) {
    return await invoke<FavPage>('get_fav_resources', { mediaId, page })
  }
  return {
    videos: [],
    mediaId,
    mediaCount: 0,
    hasMore: false,
  }
}
