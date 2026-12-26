<script setup lang="ts">
/** 组装桌面视图与弹窗，保留跨页的云存储上传队列，所有点播均交给播放仓库。 */
import { ref, computed, reactive, onMounted, onUnmounted, watch } from 'vue'
import { ACCOUNT_CHECK_INTERVAL, useAccount } from '@/composables/useAccount'
import { useFavFolders } from '@/composables/useFavFolders'
import { usePlaylists } from '@/composables/usePlaylists'
import { useR2Drive } from '@/composables/useR2Drive'
import { usePlaybackControls } from '@/composables/usePlaybackControls'
import { findVisibleFav } from '@/utils/favFolders'
import { forgetPlaylist, home, retainVisibleFavs, travel, visit, type LocationEntry } from '@/utils/navigation'
import { playlistTracks, withPlaylistQualities } from '@/utils/playlists'
import Discovery from '@/components/Discovery.vue'
import DownloadPanel from '@/components/DownloadPanel.vue'
import TitleBar from '@/components/TitleBar.vue'
import Sidebar from '@/components/Sidebar.vue'
import TrackTable from '@/components/TrackTable.vue'
import PlayerBar from '@/components/PlayerBar.vue'
import QueueDrawer from '@/components/QueueDrawer.vue'
import PageSelectModal from '@/components/PageSelectModal.vue'
import FavFolderDialog from '@/components/FavFolderDialog.vue'
import PlaylistDialog from '@/components/PlaylistDialog.vue'
import PlaylistPage from '@/components/PlaylistPage.vue'
import R2Page from '@/components/R2Page.vue'
import AccountModal from '@/components/AccountModal.vue'
import { usePlayerStore } from '@/stores/player'
import { MOCK_VIDEOS } from '@/stores/mockData'
import type { DownloadTask, TaskAction, Video, CachedTrackItem, PlayHistoryItem } from '@/types/music'
import {
  apiSearch,
  apiExportLogs,
  apiOpenLocalFolder,
  apiGetVideoDetail,
  apiCacheVideoPages,
  apiDownloads,
  apiControlDownload,
  apiGetCachedTracks,
  apiDeleteCachedTrack,
  apiClearAudioCache,
  apiGetHistory,
  apiClearPlayHistory,
  apiGetSearchHistory,
  apiRemoveSearchHistory,
  apiClearSearchHistory,
  apiGetFavResources,
  isTauri,
} from '@/services/tauriBridge'
import {
  HardDriveDownload,
  Clock,
  FolderHeart,
  Search,
  Trash2,
  Loader2,
  AlertCircle,
  CheckCircle2,
  X,
} from 'lucide-vue-next'
import { formatSize } from '@/utils/format'

const player = usePlayerStore()
/** 首个云存储服务是 R2，主窗口负责保留跨页任务，切换连接只清理云端曲目。 */
const cloudStorage = useR2Drive(() => player.clearR2Tracks())

/** 入口聚焦复用已有的主窗口搜索框。 */
const titleBar = ref<InstanceType<typeof TitleBar>>()
/** 窗口快捷键、系统菜单和媒体按键均控制当前播放器。 */
const { trayPlatform, exit } = usePlaybackControls(player, () => titleBar.value?.openShortcuts())
/** 导航只记录云盘页面标识，桶名、目录和凭据不进入访问历史。 */
const currentNav = ref('discover')
const routeStack = ref(home())
const content = ref<HTMLElement>()
const searchIntent = ref<LocationEntry['intent']>()
let viewGeneration = 0
let pageGeneration = 0

/** 切换主视图时清理上一页加载状态，隔离云盘、歌单和收藏夹的旧请求。 */
function navigate(entry: LocationEntry, remember: boolean): number {
  if (remember) visit(routeStack.value, entry)
  closePages()
  void cloudStorage.open(entry.nav === 'cloud-storage')
  playlists.show(null)
  void playlists.open(entry.nav.startsWith('playlist-') ? Number(entry.nav.slice('playlist-'.length)) : null)
  // 离开收藏夹时立即释放旧内容，避免隐藏当前项或切换列表时沿用上一次的分页数据。
  if (currentNav.value.startsWith('fav-')) {
    favFolderVideos.value = []
    favPage.value = 1
    favHasMore.value = false
  }
  currentNav.value = entry.nav
  currentQuery.value = entry.query
  searchIntent.value = entry.intent
  isLoadingMore.value = false
  isSearching.value = false
  content.value?.scrollTo(0, 0)
  dismissNotice()
  return ++viewGeneration
}

/** 访问已有记录时复用原搜索或曲库加载逻辑，避免再次压入访问历史。 */
function handleTravel(step: -1 | 1): void {
  const target = travel(routeStack.value, step)
  if (target) restorePage(target)
}

/** 隐藏收藏夹、删除歌单与前后退都恢复原有页面，保留搜索意图且不追加新记录。 */
function restorePage(target: LocationEntry): void {
  if (target.query) void handleSearch(target.query, target.intent, false)
  else void handleNavChange(target.nav, false)
}
const currentQuery = ref('')
const isSearching = ref(false)
const searchPage = ref(1)
const searchTotalPages = ref(1)
const isLoadingMore = ref(false)

// 持久化的搜索历史
const searchHistory = ref<string[]>([])

// 顶部反馈提示（错误 / 通知）
const noticeMsg = ref('')
const noticeKind = ref<'info' | 'error'>('info')
let noticeTimer: number | null = null

/** 账号检测与会话变更共用同一来源，收藏夹只跟随已验证的身份。 */
const account = reactive(useAccount())
/** 后台只读检测定时器，主窗口销毁时停止。 */
let accountTimer: number | undefined
/** 完整收藏夹只用于编辑，本机可见列表同时控制侧栏和导航。 */
const favorites = reactive(useFavFolders())

// 模态弹层
const isAccountOpen = ref(false)
const isPageModalOpen = ref(false)
const isLoadingPages = ref(false)
/** 选集弹窗可用于点播或选择加入歌单的分 P，二者互斥。 */
const addingPages = ref(false)
const selectedVideoForPages = ref<Video | null>(null)

// 歌曲数据（桌面容器初始为空等待真实搜索；仅浏览器预览使用演示数据）
const searchVideos = ref<Video[]>(isTauri() ? [] : MOCK_VIDEOS)
const cachedTracks = ref<CachedTrackItem[]>([])
const cachedTotalSize = ref(0)
const historyItems = ref<PlayHistoryItem[]>([])
const favFolderVideos = ref<Video[]>([])
/** 公开和私密收藏夹共用当前账号的可见列表，隐藏或登出后立即停止翻页。 */
const currentFav = computed(() => findVisibleFav(favorites.visible, currentNav.value))
const favPage = ref(1)
const favHasMore = ref(false)

/** 显示顶部短暂中文状态或错误通知。 */
function showNotice(msg: string, kind: 'info' | 'error' = 'info') {
  noticeMsg.value = msg
  noticeKind.value = kind
  if (noticeTimer !== null) {
    clearTimeout(noticeTimer)
  }
  noticeTimer = window.setTimeout(() => {
    noticeMsg.value = ''
    noticeTimer = null
  }, 4500)
}

/** 主动关闭当前通知条或播放错误。 */
function dismissNotice() {
  noticeMsg.value = ''
  player.clearError()
}

/** 将缓存记录适配为保留原 cid、分P序号与时长的单分P视频（离线可零网络点播）。 */
function cachedItemToVideo(c: CachedTrackItem): Video {
  return {
    bvid: c.bvid,
    cachedQuality: c.qualityId,
    aid: 0,
    title: c.title,
    pic: c.cover,
    ownerName: c.artist,
    ownerMid: 0,
    duration: c.duration,
    pages: [
      {
        cid: c.cid,
        page: c.pageIndex || 1,
        part: c.part || c.title,
        duration: c.duration,
      },
    ],
  }
}

/** 将播放记录适配为可供列表点播的单分P视频。 */
function historyItemToVideo(h: PlayHistoryItem): Video {
  return {
    bvid: h.bvid,
    aid: 0,
    title: h.title,
    pic: h.cover,
    ownerName: h.artist,
    ownerMid: 0,
    duration: h.duration,
    pages: [
      {
        cid: h.cid,
        page: h.pageIndex || 1,
        part: h.part || h.title,
        duration: h.duration,
      },
    ],
  }
}

const cachedVideos = computed(() => cachedTracks.value.map(cachedItemToVideo))
const historyVideos = computed(() => historyItems.value.map(historyItemToVideo))

/** 本地歌单与账号收藏夹分开管理，删除后同时清理前后退中的入口。 */
const playlists = reactive(usePlaylists(
  showNotice,
  id => { void handleNavChange('playlist-' + id) },
  id => restorePage(forgetPlaylist(routeStack.value, id)),
))
/** 只给当前歌单匹配本机已有音质，播放时无需先补全整张合集。 */
const playlistVideos = computed(() => withPlaylistQualities(playlists.tracks, cachedTracks.value))

/** 刷新持久化的搜索历史列表。 */
async function refreshSearchHistory() {
  try {
    searchHistory.value = await apiGetSearchHistory()
  } catch (e) {
    console.error('获取搜索历史失败', e)
  }
}

/** 删除单条搜索历史并同步刷新。 */
async function handleRemoveSearchHistory(keyword: string) {
  try {
    await apiRemoveSearchHistory(keyword)
    searchHistory.value = searchHistory.value.filter((k) => k !== keyword)
  } catch (e) {
    showNotice('删除搜索历史失败', 'error')
  }
}

/** 清空全部搜索历史并同步刷新。 */
async function handleClearSearchHistory() {
  try {
    await apiClearSearchHistory()
    searchHistory.value = []
  } catch (e) {
    showNotice('清空搜索历史失败', 'error')
  }
}

/** 切换到搜索视图并加载第一页关键词结果，失败时展示中文提示。 */
async function handleSearch(query: string, intent?: LocationEntry['intent'], remember = true) {
  const trimmed = query.trim()
  if (!trimmed) return

  const generation = navigate({ nav: 'discover', query: trimmed, intent }, remember)
  searchVideos.value = []
  searchTotalPages.value = 1
  isSearching.value = true
  searchPage.value = 1

  try {
    const res = await apiSearch(trimmed, 1)
    if (generation !== viewGeneration) return
    searchVideos.value = res.videos
    searchPage.value = res.page
    searchTotalPages.value = res.totalPages
    await refreshSearchHistory()
  } catch (err) {
    if (generation !== viewGeneration) return
    showNotice(typeof err === 'string' ? err : '搜索请求失败，请稍后重试', 'error')
  } finally {
    if (generation === viewGeneration) isSearching.value = false
  }
}

/** 加载搜索结果的下一页并去重追加。 */
async function handleLoadMoreSearch() {
  if (isLoadingMore.value || !currentQuery.value || searchPage.value >= searchTotalPages.value) {
    return
  }
  const generation = viewGeneration
  isLoadingMore.value = true
  try {
    const nextPage = searchPage.value + 1
    const res = await apiSearch(currentQuery.value, nextPage)
    if (generation !== viewGeneration) return
    const seen = new Set(searchVideos.value.map((v) => v.bvid))
    for (const v of res.videos) {
      if (!seen.has(v.bvid)) {
        searchVideos.value.push(v)
        seen.add(v.bvid)
      }
    }
    searchPage.value = res.page
    searchTotalPages.value = res.totalPages
  } catch (err) {
    if (generation === viewGeneration) showNotice(typeof err === 'string' ? err : '加载更多搜索结果失败', 'error')
  } finally {
    if (generation === viewGeneration) isLoadingMore.value = false
  }
}

/** 刷新缓存展示列表与总占用，读取失败时保留当前界面。 */
async function refreshCacheList() {
  try {
    const list = await apiGetCachedTracks()
    cachedTracks.value = list
    cachedTotalSize.value = list.reduce((acc, cur) => acc + (cur.sizeBytes || 0), 0)
  } catch (e) {
    console.error('获取缓存曲目失败', e)
  }
}

/** 删除单条本地缓存曲目并刷新缓存统计。 */
async function handleDeleteCachedAt(index: number) {
  const target = cachedTracks.value[index]
  if (!target) return
  try {
    await apiDeleteCachedTrack(target.fileName)
    await refreshCacheList()
    showNotice(`已删除缓存：${target.part || target.title}`)
  } catch (err) {
    showNotice(typeof err === 'string' ? err : '删除缓存失败（可能正在播放）', 'error')
  }
}

/** 清空全部本地音频缓存并刷新缓存统计。 */
async function handleClearCache() {
  try {
    const removed = await apiClearAudioCache()
    await refreshDownloads()
    await refreshCacheList()
    showNotice(`已清理 ${removed} 个音频缓存文件`)
  } catch (err) {
    showNotice(typeof err === 'string' ? err : '清空缓存失败', 'error')
  }
}

/** 从桥接层刷新最近播放列表。 */
async function refreshHistoryList() {
  try {
    historyItems.value = await apiGetHistory()
  } catch (e) {
    console.error('获取播放历史失败', e)
  }
}

/** 清空持久化播放历史并同步当前列表。 */
async function handleClearHistory() {
  try {
    await apiClearPlayHistory()
    historyItems.value = []
    showNotice('已清空最近播放记录')
  } catch (e) {
    showNotice('清空播放历史失败', 'error')
  }
}

/** 隐藏当前收藏夹时回到最近的有效页面，其他页面只清理历史，不打断播放或重新加载。 */
watch(() => favorites.visible, folders => {
  const target = retainVisibleFavs(routeStack.value, folders.map(folder => folder.id))
  if (currentNav.value.startsWith('fav-') && !currentFav.value) restorePage(target)
})

/** 云盘与本地页共用缓存索引，收藏夹只允许访问当前账号可见的条目。 */
async function handleNavChange(nav: string, remember = true): Promise<void> {
  if (nav.startsWith('fav-') && !findVisibleFav(favorites.visible, nav)) return
  const generation = navigate({ nav, query: '' }, remember)
  if (nav === 'cache') {
    await Promise.all([refreshCacheList(), refreshDownloads()])
  } else if (nav === 'cloud-storage') {
    await refreshCacheList()
  } else if (nav === 'history' || nav === 'discover') {
    await refreshHistoryList()
  } else if (currentFav.value) {
    isSearching.value = true
    try {
      const pageRes = await apiGetFavResources(currentFav.value.id, 1)
      if (generation !== viewGeneration) return
      favFolderVideos.value = pageRes.videos
      favHasMore.value = pageRes.hasMore
    } catch (err) {
      if (generation !== viewGeneration) return
      showNotice(typeof err === 'string' ? err : '拉取收藏夹歌曲失败', 'error')
      favFolderVideos.value = []
      favHasMore.value = false
    } finally {
      if (generation === viewGeneration) isSearching.value = false
    }
  }
}

/** 仅为当前账号仍可见的收藏夹加载下一页，离开页面后丢弃迟到结果。 */
async function handleLoadMoreFav(): Promise<void> {
  const folder = currentFav.value
  if (isLoadingMore.value || !folder || !favHasMore.value) return
  const generation = viewGeneration
  isLoadingMore.value = true
  try {
    const nextPage = favPage.value + 1
    const pageRes = await apiGetFavResources(folder.id, nextPage)
    if (generation !== viewGeneration) return
    const seen = new Set(favFolderVideos.value.map((v) => v.bvid))
    for (const v of pageRes.videos) {
      if (!seen.has(v.bvid)) {
        favFolderVideos.value.push(v)
        seen.add(v.bvid)
      }
    }
    favPage.value = nextPage
    favHasMore.value = pageRes.hasMore
  } catch (err) {
    if (generation === viewGeneration) showNotice(typeof err === 'string' ? err : '加载更多收藏夹曲目失败', 'error')
  } finally {
    if (generation === viewGeneration) isLoadingMore.value = false
  }
}

/** 把用户选择的视频与分P交给播放状态仓库。 */
function handlePlay(video: Video, pageIndex = 0) {
  void player.playVideo(video, pageIndex)
}

/** 关闭或切页时使未完成的详情请求失效，避免旧结果打开新的歌单弹窗。 */
function closePages(): void {
  pageGeneration++
  isPageModalOpen.value = false
  isLoadingPages.value = false
  selectedVideoForPages.value = null
}

/** 已经指定 cid 的来源直接保存该曲，未指定的合集先选分 P，绝不默认首 P。 */
function handleAdd(video: Video, cid?: number): void {
  if (cid === undefined && video.pages.length !== 1) {
    void handleOpenPages(video, true)
    return
  }
  choosePlaylist(video, cid === undefined ? undefined : new Set([cid]))
}

/** 捕获点击时的分 P 快照，保存期间切歌不会改变待添加内容。 */
function choosePlaylist(video: Video, cids?: ReadonlySet<number>): void {
  const tracks = playlistTracks(video, cids)
  closePages()
  if (!tracks.length) return showNotice('没有可添加的分 P，请重新选择', 'error')
  dismissNotice()
  playlists.show({ kind: 'add', tracks })
}

/** 选集选择器复用详情接口，单曲添加时跳过多选，已有历史和缓存行添加时无需联网。 */
async function handleOpenPages(video: Video | null | undefined, adding = false): Promise<void> {
  if (!video) return
  const generation = ++pageGeneration
  addingPages.value = adding
  isLoadingPages.value = false
  selectedVideoForPages.value = video
  isPageModalOpen.value = true

  // 历史行只包含当时播放的一个分P，打开选集时需要取回完整列表。
  if (!video.pages?.length || (!adding && video.aid === 0 && !video.cachedQuality)) {
    isLoadingPages.value = true
    try {
      const detailed = await apiGetVideoDetail(video.bvid)
      if (generation !== pageGeneration) return
      if (adding && detailed.pages.length <= 1) return choosePlaylist(detailed)
      selectedVideoForPages.value = detailed
    } catch (err) {
      if (generation !== pageGeneration) return
      closePages()
      showNotice(typeof err === 'string' ? err : '加载分P列表失败', 'error')
    } finally {
      if (generation === pageGeneration) isLoadingPages.value = false
    }
  }
}

/** 播放弹窗选中的分P并关闭选择器。 */
function handleSelectPage(pageIndex: number): void {
  if (selectedVideoForPages.value) {
    void player.playVideo(selectedVideoForPages.value, pageIndex)
    closePages()
  }
}

/** 只打开固定的本地目录，预览环境不调用桌面命令。 */
async function openFolder(logs: boolean) {
  if (!isTauri()) return showNotice('请在桌面客户端中打开目录')
  try { await apiOpenLocalFolder(logs) }
  catch { showNotice('无法打开本地目录', 'error') }
}

/** 先说明导出范围，成功后展示完整落盘位置。 */
async function exportLogs() {
  if (!isTauri()) return showNotice('请在桌面客户端中导出日志')
  if (!window.confirm('将导出最近 8 份本地日志，包含事件时间、HTTP 状态码、音质和进度。不会包含 Cookie、搜索词、音频文件或个人配置。继续导出？')) return
  try {
    const path = await apiExportLogs()
    window.alert(`日志已导出到\n${path}`)
  } catch (err) {
    showNotice(typeof err === 'string' ? err : '导出日志失败', 'error')
  }
}

const downloads = ref<DownloadTask[]>([])
let taskTimer: number | undefined
let taskGeneration = 0

/** 仅在有活动任务时轮询；旧请求不能覆盖暂停或移除后的快照。 */
async function refreshDownloads() {
  const generation = ++taskGeneration
  window.clearTimeout(taskTimer)
  try {
    const list = await apiDownloads()
    if (generation !== taskGeneration) return
    const previous = new Map(downloads.value.map(t => [t.bvid, t]))
    downloads.value = list
    const failed = list.find(t => t.state === 'failed' && previous.get(t.bvid)?.state !== 'failed')
    if (failed) showNotice(failed.error, 'error')
    if (list.some(t => t.donePages !== previous.get(t.bvid)?.donePages)) void refreshCacheList()
    // 一秒刷新一次足以跟上分P级进度，空闲后停止后台轮询。
    if (list.some(t => ['running', 'pending'].includes(t.state))) {
      taskTimer = window.setTimeout(refreshDownloads, 1000)
    }
  } catch {
    if (generation === taskGeneration) showNotice('读取下载进度失败，请重新打开本地缓存', 'error')
  }
}

onUnmounted(() => {
  closePages()
  void cloudStorage.open(false)
  cloudStorage.stop()
  void playlists.open(null)
  window.clearInterval(accountTimer)
  account.invalidateCheck()
  account.dismiss()
  void favorites.setAccount()
  taskGeneration++
  window.clearTimeout(taskTimer)
  window.clearTimeout(noticeTimer ?? undefined)
  if (mockTimer) clearInterval(mockTimer)
  window.removeEventListener('keydown', dismissLayer)
})

/** 调整单项或批量下载状态，确认入库后再刷新。 */
async function controlDownload(action: TaskAction, bvid?: string) {
  try {
    await apiControlDownload(action, bvid)
    await refreshDownloads()
    await refreshCacheList()
  } catch (err) {
    showNotice(typeof err === 'string' ? err : '下载任务操作失败', 'error')
  }
}

/** 缓存合集只等待入队，切换页面不影响后台任务。 */
async function handleCacheAll(video: Video) {
  if (!isTauri()) return showNotice('请在桌面客户端中缓存合集')
  try {
    await apiCacheVideoPages(video, player.quality)
    showNotice('已加入下载队列，可在「本地缓存」查看进度')
    await refreshDownloads()
  } catch (err) {
    showNotice(typeof err === 'string' ? err : '加入下载队列失败', 'error')
  }
}

/** 身份改变后清理原账号的导航记录，保留当前本地页面和播放状态。 */
function resetAccountNavigation(): void {
  routeStack.value = home()
  if (currentNav.value.startsWith('fav-')) void handleNavChange('discover', false)
  else visit(routeStack.value, { nav: currentNav.value, query: currentQuery.value, intent: searchIntent.value })
}

/** 切换、过期或登出时同步卸载编辑器，避免新账号误用旧名单。 */
watch(() => account.user?.mid, (mid, previous) => {
  if (previous) resetAccountNavigation()
  void favorites.setAccount(mid)
}, { flush: 'sync' })

/** 关闭弹窗不干预系统浏览器，写入或删除会话期间需等待结果。 */
function closeAccount(): void {
  if (account.operation === 'saving' || account.operation === 'logout') return
  isAccountOpen.value = false
  account.dismiss()
}

/** 仅在用户手动导入或退出成功后刷新主界面，打开网页不改变当前身份。 */
async function changeAccount(action: 'saving' | 'logout', cookie?: string): Promise<void> {
  const previous = account.user?.mid
  if (!await account.change(action, cookie)) return
  closeAccount()
  if (action === 'logout') {
    showNotice('已退出登录并清除本地会话')
  } else {
    if (previous === account.user?.mid) void favorites.refresh()
    showNotice(`已登录，${account.user?.uname || 'B 站用户'}`)
  }
}

// 成功开播才触发自动上传。缓存命中不产生新下载，不能只监听缓存列表更新。
watch(() => player.lastPlayedCache, item => {
  if (item) void cloudStorage.enqueuePlayed(item)
}, { flush: 'sync' })

// 后台传输失败不打断点播，在主界面提示用户前往云存储重试。
watch(() => cloudStorage.paused, paused => {
  if (paused && currentNav.value !== 'cloud-storage') showNotice('上传已暂停，请在「云存储」中重试', 'error')
})

// 播放下载产生新缓存文件时自动刷新侧栏缓存大小
watch(
  () => player.lastCacheUpdatedAt,
  (ts) => {
    if (ts > 0) {
      void refreshCacheList()
    }
  }
)

// 模拟纯网页预览环境下的进度推进
let mockTimer: number | null = null
watch(
  () => player.isPlaying,
  (playing) => {
    if (!isTauri()) {
      if (playing) {
        mockTimer = window.setInterval(() => {
          if (player.currentTime >= player.duration) {
            player.onTrackEnded()
          } else {
            player.currentTime += 1
          }
        }, 1000)
      } else if (mockTimer) {
        clearInterval(mockTimer)
        mockTimer = null
      }
    }
  }
)

/** 退出最近打开的浮层，不影响音频播放。 */
function dismissLayer(event: KeyboardEvent): void {
  if (event.key !== 'Escape' || event.defaultPrevented) return
  // 原生对话框由 cancel 事件关闭，避免 Escape 同时关闭底层队列。
  if (playlists.dialog || favorites.editing) return
  if (isPageModalOpen.value) closePages()
  else if (isAccountOpen.value) closeAccount()
  else if (player.isQueueOpen) player.isQueueOpen = false
  else dismissNotice()
}

watch(() => player.lastHistoryUpdatedAt, () => { void refreshHistoryList() })

onMounted(async () => {
  window.addEventListener('keydown', dismissLayer)
  void playlists.refresh()
  // 桌面启动时先并行加载路径和登录状态，离线不阻塞本地列表和播放器初始化。
  if (isTauri()) {
    void cloudStorage.restore()
    void account.loadPath()
    void account.check()
    accountTimer = window.setInterval(account.recheck, ACCOUNT_CHECK_INTERVAL)
  }
  await player.initPreferences()
  void refreshHistoryList()
  void refreshDownloads()
  void refreshCacheList()
  void refreshSearchHistory()

  // 仅浏览器非 Tauri 预览环境预填首曲演示数据
  if (!isTauri() && searchVideos.value.length > 0) {
    player.currentVideo = searchVideos.value[0]
    player.currentPageIndex = 0
    player.duration = searchVideos.value[0].pages[0]?.duration || 269
  }
})
</script>

<template>
  <div class="music-shell">
    <!-- 顶部标题栏（支持原生无边框拖拽移动与窗口控制） -->
    <TitleBar
      ref="titleBar"
      :tray-platform="trayPlatform"
      @exit="exit"
      :query="currentQuery"
      :can-back="routeStack.index > 0"
      :can-forward="routeStack.index < routeStack.entries.length - 1"
      @travel="handleTravel"
      :user-name="account.title"
      :user-avatar="account.user?.avatar"
      :search-history="searchHistory"
      @search="handleSearch"
      @remove-history="handleRemoveSearchHistory"
      @clear-history="handleClearSearchHistory"
      @open-account="isAccountOpen = true"
    />

    <!-- 全局状态 / 错误提示条 -->
    <div
      v-if="player.lastError || noticeMsg"
      role="status" class="notice flex items-center justify-between gap-3"
      :class="
        player.lastError || noticeKind === 'error'
          ? 'bg-red-500/10 border-red-500/30 text-red-300'
          : 'bg-emerald-500/10 border-emerald-500/30 text-emerald-300'
      "
    >
      <div class="flex items-center gap-2 min-w-0">
        <AlertCircle v-if="player.lastError || noticeKind === 'error'" class="w-4 h-4 shrink-0" />
        <CheckCircle2 v-else class="w-4 h-4 shrink-0" />
        <span class="truncate">{{ player.lastError || noticeMsg }}</span>
      </div>
      <button
        class="p-0.5 rounded hover:bg-white/10 transition-colors shrink-0"
        title="关闭提示"
        @click="dismissNotice"
      >
        <X class="w-3.5 h-3.5" />
      </button>
    </div>

    <!-- 主体：侧边栏 + 内容区 + 播放队列抽屉 -->
    <div class="contents">
      <!-- 左侧边栏 -->
      <Sidebar
        :current-nav="currentNav"
        :playlists="playlists.lists"
        :playlist-error="playlists.listError"
        @create-playlist="playlists.show({ kind: 'create' })"
        @refresh-playlists="playlists.refresh"
        :fav-folders="favorites.visible"
        :has-fav-folders="favorites.folders.length > 0"
        :fav-loading="favorites.loading"
        :fav-error="favorites.loadError"
        :logged-in="!!account.user"
        :active-tasks="downloads.filter(t => t.state === 'running' || t.state === 'pending').length"
        @open-account="isAccountOpen = true"
        :cached-size-str="formatSize(cachedTotalSize)"
        @change-nav="handleNavChange"
        @refresh-favs="favorites.refresh"
        @edit-favs="favorites.edit"
        @open-logs="openFolder(true)"
        @export-logs="exportLogs"
      />

      <!-- 中间内容滚动区 -->
      <main class="workspace" ref="content">
        <Discovery v-if="currentNav === 'discover' && !currentQuery" :recent="historyVideos"
          @add-to-playlist="handleAdd"
          @search="handleSearch" @history="handleNavChange('history')" @play="handlePlay"
          @pages="handleOpenPages" @cache="handleCacheAll" />
        <div v-else-if="currentNav === 'discover'" class="library-page">
          <div class="page-heading">
            <h1 class="truncate"><Search />{{ currentQuery }}</h1>
            <span v-if="!isSearching">{{ searchVideos.length }} 项结果</span>
          </div>
          <p v-if="searchIntent && searchVideos.length" class="intent">
            {{ searchIntent === 'download' ? '选择目标合集，点击「缓存合集」开始下载' : '选择一个合集播放，或从分 P 列表中挑选曲目' }}
          </p>
          <!-- 搜索加载指示 -->
          <div v-if="isSearching" class="py-12 flex flex-col items-center justify-center gap-2 text-neutral-400">
            <Loader2 class="w-6 h-6 animate-spin text-bili-hot" />
            <span class="text-xs">正在搜索 B 站音乐内容...</span>
          </div>

          <!-- 空提示 -->
          <div
            v-else-if="searchVideos.length === 0"
            class="py-16 flex flex-col items-center justify-center gap-2 text-neutral-500 text-xs"
          >
            <span>{{ currentQuery ? '未找到匹配的视频结果，换个关键词试试' : '在顶部搜索框输入歌曲、歌手或合集名称开始听歌' }}</span>
          </div>

          <!-- 歌曲列表 -->
          <div v-else class="flex flex-col gap-2">
            <TrackTable
              :download-intent="searchIntent === 'download'"
              :videos="searchVideos"
              @add-to-playlist="handleAdd"
              @play="handlePlay"
              @open-pages="handleOpenPages"
              @cache-all="handleCacheAll"
            />
            <div v-if="currentQuery && searchPage < searchTotalPages" class="flex justify-center pt-2">
              <button
                :disabled="isLoadingMore"
                class="px-4 py-1.5 rounded-xl text-xs bg-surface-panel hover:bg-surface-hover text-neutral-300 border border-surface-border transition-colors disabled:opacity-50"
                @click="handleLoadMoreSearch"
              >
                {{ isLoadingMore ? '正在加载下一页...' : `加载更多（第 ${searchPage}/${searchTotalPages} 页）` }}
              </button>
            </div>
          </div>
        </div>

        <!-- 自定义歌单只播放用户已选的分 P，编辑不改变播放中的队列。 -->
        <PlaylistPage v-else-if="playlists.current" :list="playlists.current" :tracks="playlistVideos"
          :loading="playlists.loading" :error="playlists.loadError" :busy="playlists.busy"
          @play="player.playPlaylist(playlistVideos, $event)" @edit="playlists.edit" @add="handleAdd"
          @manage="(kind, list) => playlists.show({ kind, list })"
          @retry="handleNavChange(currentNav, false)" @search="titleBar?.openSearch()" />

        <!-- 云存储入口直接展示当前服务，离开页面后不保留密码框内容。 -->
        <R2Page v-else-if="currentNav === 'cloud-storage'" :drive="cloudStorage" :cached="cachedTracks" />

        <!-- 本地缓存页 -->
        <div v-else-if="currentNav === 'cache'" class="library-page">
          <div class="flex items-center justify-between pb-3 border-b border-surface-border">
            <div class="flex flex-col gap-1">
              <div class="flex items-center gap-2">
                <HardDriveDownload class="w-5 h-5 text-bili-hot" />
                <h1 class="text-base font-bold text-white">本地离线缓存</h1>
              </div>
              <span class="text-xs text-neutral-400">
                已缓存 {{ cachedTracks.length }} 首歌曲 · 占用空间 {{ formatSize(cachedTotalSize) }}
              </span>
            </div>
            <button class="text-xs text-neutral-400 hover:text-white" @click="openFolder(false)">打开缓存目录</button>
            <button
              v-if="cachedTracks.length > 0"
              class="flex items-center gap-1 text-xs text-neutral-400 hover:text-red-400 transition-colors"
              @click="handleClearCache"
            >
              <Trash2 class="w-3.5 h-3.5" />
              清空全部缓存
            </button>
          </div>
          <DownloadPanel :tasks="downloads" @control="controlDownload" />
          <div
            v-if="cachedVideos.length === 0"
            class="py-16 text-center text-xs text-neutral-500"
          >
            还没有已缓存的音频，播放任意歌曲即可自动缓存到本地
          </div>
          <TrackTable
            v-else
            :videos="cachedVideos"
            @add-to-playlist="handleAdd"
            :show-delete="true"
            @play="handlePlay"
            @open-pages="handleOpenPages"
            @delete-item="handleDeleteCachedAt"
          />
        </div>

        <!-- 最近播放 -->
        <div v-else-if="currentNav === 'history'" class="library-page">
          <div class="flex items-center justify-between pb-3 border-b border-surface-border">
            <div class="flex items-center gap-2">
              <Clock class="w-5 h-5 text-bili-hot" />
              <h1 class="text-base font-bold text-white">最近播放历史</h1>
            </div>
            <button
              v-if="historyItems.length > 0"
              class="text-xs text-neutral-400 hover:text-red-400 transition-colors"
              @click="handleClearHistory"
            >
              清空历史记录
            </button>
          </div>
          <div
            v-if="historyVideos.length === 0"
            class="py-16 text-center text-xs text-neutral-500"
          >
            暂无播放历史
          </div>
          <TrackTable
            v-else
            :videos="historyVideos"
            @add-to-playlist="handleAdd"
            @play="handlePlay"
            @open-pages="handleOpenPages"
            @cache-all="handleCacheAll"
          />
        </div>

        <!-- 收藏夹展示 -->
        <div v-else-if="currentNav.startsWith('fav-')" class="library-page">
          <div class="flex items-center justify-between pb-3 border-b border-surface-border">
            <div class="flex items-center gap-2">
              <FolderHeart class="w-5 h-5 text-bili-hot" />
              <h1 class="text-base font-bold text-white truncate" :title="currentFav?.title">{{ currentFav?.title || '未命名收藏夹' }}</h1>
            </div>
            <span class="text-xs text-neutral-400">已加载 {{ favFolderVideos.length }} 首歌曲</span>
          </div>
          <div v-if="isSearching" class="py-12 flex flex-col items-center justify-center gap-2 text-neutral-400">
            <Loader2 class="w-6 h-6 animate-spin text-bili-hot" />
            <span class="text-xs">正在拉取收藏夹歌曲...</span>
          </div>
          <template v-else>
            <p v-if="!favFolderVideos.length" class="py-16 text-center">收藏夹中暂无可播放的内容</p>
            <TrackTable v-else
              :videos="favFolderVideos"
              @add-to-playlist="handleAdd"
              @play="handlePlay"
              @open-pages="handleOpenPages"
              @cache-all="handleCacheAll"
            />
            <div v-if="favHasMore" class="flex justify-center pt-2">
              <button
                :disabled="isLoadingMore"
                class="px-4 py-1.5 rounded-xl text-xs bg-surface-panel hover:bg-surface-hover text-neutral-300 border border-surface-border transition-colors disabled:opacity-50"
                @click="handleLoadMoreFav"
              >
                {{ isLoadingMore ? '正在加载更多...' : '加载更多收藏夹曲目' }}
              </button>
            </div>
          </template>
        </div>
      </main>

      <!-- 播放队列抽屉面板 -->
      <button v-if="player.isQueueOpen" class="queue-shade" aria-label="收起播放队列" @click="player.isQueueOpen = false"></button>
      <QueueDrawer @add-to-playlist="handleAdd" />
    </div>

    <!-- 底部吸底播放条 -->
    <PlayerBar @open-pages="handleOpenPages(player.currentVideo)"
      @add-to-playlist="player.currentVideo && handleAdd(player.currentVideo, player.currentPage?.cid)" />

    <FavFolderDialog v-if="favorites.editing" :folders="favorites.folders" :visible="favorites.visible"
      :saving="favorites.saving" :error="favorites.saveError" @close="favorites.cancel" @save="favorites.save" />

    <PlaylistDialog v-if="playlists.dialog" :request="playlists.dialog" :lists="playlists.lists"
      :busy="playlists.busy" :error="playlists.dialogError" :preview="!isTauri()"
      @close="playlists.show(null)" @submit="playlists.submit" />

    <!-- 多P选择弹窗 -->
    <PageSelectModal
      :video="selectedVideoForPages"
      :is-open="isPageModalOpen"
      :loading="isLoadingPages"
      :adding="addingPages"
      @close="closePages"
      @add-pages="selectedVideoForPages && choosePlaylist(selectedVideoForPages, $event)"
      @select-page="handleSelectPage"
    />

    <!-- 账号登录弹窗 -->
    <AccountModal
      :is-open="isAccountOpen"
      :user-info="account.user"
      :session-path="account.sessionPath"
      :status="account.status"
      :checking="account.checking"
      :checked-at="account.checkedAt"
      :operation="account.operation"
      :browser-opened="account.browserOpened"
      :error-msg="account.errorMsg"
      :desktop="isTauri()"
      @close="closeAccount"
      @browser="account.openBrowser"
      @check="account.check(true)"
      @save="changeAccount('saving', $event)"
      @logout="changeAccount('logout')"
    />
  </div>
</template>
