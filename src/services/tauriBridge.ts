/** 集中封装 Tauri 命令调用，浏览器可预览本机曲库，禁用真实云盘操作。 */
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type {
  AccountCheck,
  R2Audio, R2Config, R2Status, R2Track,
  DownloadTask, TaskAction, Preferences,
  TrayAction, TrayPlatform, TrayPlayback,
  Video,
  SearchResult,
  ResolvedAudio,
  PlayHistoryItem,
  PlaylistDirection,
  PlaylistSummary,
  CachedTrackItem,
  FavFolder,
  FavPage,
  UserInfo,
} from '@/types/music'
import { createPreviewPlaylist, MOCK_VIDEOS, previewPlaylists } from '@/stores/mockData'

/** 判断当前是否运行在 Tauri 桌面容器内。 */
export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

/** 查询或恢复桌面端已验证的连接，浏览器或未配置时返回空值，不返回密钥。 */
export async function apiR2Status(): Promise<R2Status | null> {
  return isTauri() ? invoke<R2Status | null>('r2_status') : null
}

/** 在提交凭据或读取用户选中的文件前确认桌面容器可用。 */
function requireR2Desktop(): void {
  if (!isTauri()) throw new Error('请在桌面客户端使用 R2 云盘')
}

/** 交由桌面端验证并保存新配置，浏览器预览不会收到密钥。 */
export async function apiConnectR2(config: R2Config): Promise<R2Status> {
  requireR2Desktop()
  return invoke<R2Status>('connect_r2', { config })
}

/** 清除系统凭据并撤回点播授权，清除失败时拒绝本次操作。 */
export async function apiDisconnectR2(): Promise<void> {
  requireR2Desktop()
  await invoke('disconnect_r2')
}

/** 读取当前目录下可播放的全部音频，包括子目录。 */
export async function apiListR2Tracks(): Promise<R2Track[]> {
  requireR2Desktop()
  return invoke<R2Track[]>('list_r2_tracks')
}

/** 仅用清单中的标识申请本地文件，切歌取消时返回空值。 */
export async function apiResolveR2Audio(id: string): Promise<R2Audio | null> {
  requireR2Desktop()
  return invoke<R2Audio | null>('resolve_r2_audio', { id })
}

/** 为当前连接保存本机的自动缓存选择，过期标识不能改动新连接的设置。 */
export async function apiSetCloudAutoCache(connectionId: string, enabled: boolean): Promise<void> {
  requireR2Desktop()
  return invoke('set_cloud_auto_cache', { connectionId, enabled })
}

/** 云端封面只允许访问本地受控协议，缺少图片或在浏览器预览时留空。 */
export function apiCloudCoverUrl(coverId?: string): string {
  return isTauri() && coverId && /^[a-f0-9]{64}$/.test(coverId) ? convertFileSrc(coverId, 'cloudcover') : ''
}

/**
 * 根据缓存索引中的纯文件名上传，返回 false 表示已有同名对象。
 * @param autoConnectionId 自动缓存需绑定开播时的连接，手动操作省略。
 */
export async function apiUploadR2Cached(fileName: string, autoConnectionId?: string): Promise<boolean> {
  requireR2Desktop()
  return invoke<boolean>('upload_r2_cached', autoConnectionId === undefined ? { fileName } : { fileName, autoConnectionId })
}

/**
 * 分片读取系统文件选择器交付的音频，避免在 IPC 中传递文件路径或整首音频的 JSON 数组。
 * @param file 用户选中的单个文件。只有上一片被接收后才继续读取，失败时撤销本次传输。
 * @returns 已写入时为 true，云盘已有同名对象时为 false。
 */
export async function apiUploadR2File(file: File): Promise<boolean> {
  requireR2Desktop()
  const id = await invoke<string>('begin_r2_upload', { fileName: file.name, size: file.size })
  const chunkSize = 1024 * 1024
  try {
    for (let offset = 0; offset < file.size; offset += chunkSize) {
      const bytes = await file.slice(offset, offset + chunkSize).arrayBuffer()
      const more = await invoke<boolean>('append_r2_upload', bytes, {
        headers: { 'x-r2-upload': id, 'x-r2-offset': String(offset) },
      })
      // 远端可以在请求体发送完之前拒绝重复对象，直接读取最终结果。
      if (!more) break
    }
    return await invoke<boolean>('finish_r2_upload', { id })
  } catch (error) {
    await invoke('abort_r2_upload', { id }).catch(() => {})
    throw typeof error === 'string' ? error : new Error('无法读取所选音频，请重新选择后重试')
  }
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

/** 请求关闭主窗口，后端仅在系统托盘可用时转为隐藏。 */
export async function apiWindowClose(): Promise<void> {
  if (isTauri()) {
    await invoke('window_close')
  }
}

/** 偏好保存后彻底退出桌面进程，绕过关闭窗口时的后台留存。 */
export async function apiExitApp(): Promise<void> {
  if (isTauri()) await invoke('exit_app')
}

/** 订阅主窗口的原生菜单操作，返回卸载时必须调用的注销函数。 */
export function apiListenPlayback(handle: (action: TrayAction) => void): Promise<UnlistenFn> {
  return listen<TrayAction>('playback-control', event => handle(event.payload), { target: 'main' })
}

/** 同步菜单可见状态，返回实际创建成功的系统托盘平台。 */
export function apiSyncPlaybackTray(playback: TrayPlayback): Promise<TrayPlatform> {
  return invoke<TrayPlatform>('sync_playback_tray', { playback })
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

/** 读取按新建时间倒序排列的本机歌单摘要，桌面请求失败时直接报告给调用方。 */
export async function apiListPlaylists(): Promise<PlaylistSummary[]> {
  if (isTauri()) return invoke<PlaylistSummary[]>('list_playlists')
  return Array.from(previewPlaylists, ([id, list]) => ({ id, name: list.name, trackCount: list.tracks.length })).reverse()
}

/** 读取歌单顺序下的单分 P 快照，预览也返回独立数组，避免未确认的操作改变显示顺序。 */
export async function apiGetPlaylistTracks(playlistId: number): Promise<Video[]> {
  if (isTauri()) return invoke<Video[]>('get_playlist_tracks', { playlistId })
  return [...previewPlaylists.get(playlistId)!.tracks]
}

/** 同一事务内建立歌单并写入所选分 P，空数组表示只建歌单。 */
export async function apiCreatePlaylist(name: string, tracks: Video[]): Promise<PlaylistSummary> {
  if (isTauri()) return invoke<PlaylistSummary>('create_playlist', { name, tracks })
  return { id: createPreviewPlaylist(name, tracks), name, trackCount: tracks.length }
}

/** 改名只更新本地摘要。 */
export async function apiRenamePlaylist(playlistId: number, name: string): Promise<void> {
  if (isTauri()) return invoke('rename_playlist', { playlistId, name })
  previewPlaylists.get(playlistId)!.name = name
}

/** 按稳定编号删除歌单及其曲目关联，不删除媒体文件。 */
export async function apiDeletePlaylist(playlistId: number): Promise<void> {
  if (isTauri()) return invoke('delete_playlist', { playlistId })
  previewPlaylists.delete(playlistId)
}

/** 追加已选分 P，返回跳过重复项后实际新增的曲目数。 */
export async function apiAddPlaylistTracks(playlistId: number, tracks: Video[]): Promise<number> {
  if (isTauri()) return invoke<number>('add_playlist_tracks', { playlistId, tracks })
  const saved = previewPlaylists.get(playlistId)!.tracks
  const before = saved.length
  for (const track of tracks) {
    if (!saved.some(v => v.bvid === track.bvid && v.pages[0].cid === track.pages[0].cid)) saved.push(track)
  }
  return saved.length - before
}

/** 按视频和原始 cid 移除一条关联，或向上、向下移动一位。 */
export async function apiEditPlaylistTrack(
  playlistId: number, bvid: string, cid: number, action: PlaylistDirection | 'remove'
): Promise<void> {
  if (isTauri()) {
    const target = { playlistId, bvid, cid }
    return action === 'remove'
      ? invoke('remove_playlist_track', target)
      : invoke('move_playlist_track', { ...target, direction: action })
  }
  const tracks = previewPlaylists.get(playlistId)!.tracks
  const index = tracks.findIndex(v => v.bvid === bvid && v.pages[0].cid === cid)
  if (index < 0) return
  const [track] = tracks.splice(index, 1)
  if (action !== 'remove') tracks.splice(Math.max(0, index + (action === 'up' ? -1 : 1)), 0, track)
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

/** 只读检测本地会话，网络失败时抛错以便保留上次已验证的账号资料。 */
export async function apiGetUserInfo(): Promise<AccountCheck> {
  if (isTauri()) {
    return await invoke<AccountCheck>('get_user_info')
  }
  return {
    hasSession: false,
    isLogin: false,
    uname: '',
    mid: 0,
    avatar: '',
  }
}

/** 仅请求系统默认浏览器打开固定的 B 站首页，不传地址、登录凭据或个人资料。 */
export async function apiOpenBilibili(): Promise<void> {
  if (!isTauri()) throw new Error('请在桌面客户端中打开 B 站')
  await invoke('open_bilibili')
}

/** 保存用户 Cookie 并返回经 `/nav` 校验后的账号信息。 */
export async function apiSaveCookie(cookieStr: string): Promise<UserInfo> {
  if (!isTauri()) throw new Error('请在桌面客户端中登录')
  return invoke<UserInfo>('save_cookie', { cookieStr })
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

/** 按已验证账号的 mid 读取本机隐藏的收藏夹编号，预览不访问配置文件。 */
export async function apiLoadHiddenFavFolders(mid: number): Promise<number[]> {
  return isTauri() ? invoke<number[]>('load_hidden_fav_folders', { mid }) : []
}

/** 只在本机保存该账号的隐藏编号，空数组表示全部显示，不向 B 站提交修改。 */
export async function apiSaveHiddenFavFolders(mid: number, hiddenIds: number[]): Promise<void> {
  if (!isTauri()) throw new Error('请在桌面客户端中设置收藏夹显示')
  await invoke('save_hidden_fav_folders', { mid, hiddenIds })
}

/** 获取当前登录用户的收藏夹列表，包含本机已隐藏的项目，以便重新勾选。 */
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
