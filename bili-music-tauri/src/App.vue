<script setup lang="ts">
/** 组装桌面视图与弹窗，通过桥接层加载列表，通过播放仓库转发点播与缓存操作。 */
import { ref, computed, onMounted, watch } from 'vue'
import TitleBar from '@/components/TitleBar.vue'
import Sidebar from '@/components/Sidebar.vue'
import TrackTable from '@/components/TrackTable.vue'
import PlayerBar from '@/components/PlayerBar.vue'
import QueueDrawer from '@/components/QueueDrawer.vue'
import PageSelectModal from '@/components/PageSelectModal.vue'
import AccountModal from '@/components/AccountModal.vue'
import { usePlayerStore } from '@/stores/player'
import { MOCK_VIDEOS } from '@/stores/mockData'
import type { Video, CachedTrackItem, PlayHistoryItem, FavFolder, UserInfo } from '@/types/music'
import {
  apiSearch,
  apiGetVideoDetail,
  apiCacheVideoPages,
  apiGetCachedTracks,
  apiDeleteCachedTrack,
  apiClearAudioCache,
  apiGetHistory,
  apiClearPlayHistory,
  apiGetSearchHistory,
  apiRemoveSearchHistory,
  apiClearSearchHistory,
  apiGetUserInfo,
  apiGetSessionPath,
  apiGetUserFavFolders,
  apiGetFavResources,
  isTauri,
} from '@/services/tauriBridge'
import {
  HardDriveDownload,
  Clock,
  FolderHeart,
  Sparkles,
  Trash2,
  Loader2,
  AlertCircle,
  CheckCircle2,
  X,
} from 'lucide-vue-next'
import { formatSize } from '@/utils/format'

const player = usePlayerStore()

// 视图导航：discover | cache | history | fav-{id}
const currentNav = ref('discover')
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

// 账号与会话状态
const userInfo = ref<UserInfo | null>(null)
const sessionPath = ref('')
const favFolders = ref<FavFolder[]>([])

// 模态弹层
const isAccountOpen = ref(false)
const isPageModalOpen = ref(false)
const isLoadingPages = ref(false)
const selectedVideoForPages = ref<Video | null>(null)

// 歌曲数据（桌面容器初始为空等待真实搜索；仅浏览器预览使用演示数据）
const searchVideos = ref<Video[]>(isTauri() ? [] : MOCK_VIDEOS)
const cachedTracks = ref<CachedTrackItem[]>([])
const cachedTotalSize = ref(0)
const historyItems = ref<PlayHistoryItem[]>([])
const favFolderVideos = ref<Video[]>([])
const currentFavId = ref<number>(0)
const currentFavTitle = ref('B站云端歌单')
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
async function handleSearch(query: string) {
  const trimmed = query.trim()
  if (!trimmed) return

  currentQuery.value = trimmed
  currentNav.value = 'discover'
  isSearching.value = true
  searchPage.value = 1

  try {
    const res = await apiSearch(trimmed, 1)
    searchVideos.value = res.videos
    searchPage.value = res.page
    searchTotalPages.value = res.totalPages
    await refreshSearchHistory()
  } catch (err) {
    showNotice(typeof err === 'string' ? err : '搜索请求失败，请稍后重试', 'error')
  } finally {
    isSearching.value = false
  }
}

/** 加载搜索结果的下一页并去重追加。 */
async function handleLoadMoreSearch() {
  if (isLoadingMore.value || !currentQuery.value || searchPage.value >= searchTotalPages.value) {
    return
  }
  isLoadingMore.value = true
  try {
    const nextPage = searchPage.value + 1
    const res = await apiSearch(currentQuery.value, nextPage)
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
    showNotice(typeof err === 'string' ? err : '加载更多搜索结果失败', 'error')
  } finally {
    isLoadingMore.value = false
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

/** 刷新当前账号可读取的收藏夹列表。 */
async function refreshFavFolders() {
  try {
    favFolders.value = await apiGetUserFavFolders()
  } catch (e) {
    showNotice('获取收藏夹列表失败', 'error')
  }
}

/** 根据导航选择刷新对应列表，收藏夹内容按第一页加载。 */
async function handleNavChange(nav: string) {
  currentNav.value = nav
  if (nav === 'cache') {
    await refreshCacheList()
  } else if (nav === 'history') {
    await refreshHistoryList()
  } else if (nav.startsWith('fav-')) {
    const folderId = parseInt(nav.replace('fav-', ''), 10)
    currentFavId.value = folderId
    favPage.value = 1
    const folder = favFolders.value.find((f) => f.id === folderId)
    if (folder) {
      currentFavTitle.value = folder.title
    }
    isSearching.value = true
    try {
      const pageRes = await apiGetFavResources(folderId, 1)
      favFolderVideos.value = pageRes.videos
      favHasMore.value = pageRes.hasMore
    } catch (err) {
      showNotice(typeof err === 'string' ? err : '拉取收藏夹歌曲失败', 'error')
      favFolderVideos.value = []
      favHasMore.value = false
    } finally {
      isSearching.value = false
    }
  }
}

/** 加载当前收藏夹的下一页条目。 */
async function handleLoadMoreFav() {
  if (isLoadingMore.value || !currentFavId.value || !favHasMore.value) return
  isLoadingMore.value = true
  try {
    const nextPage = favPage.value + 1
    const pageRes = await apiGetFavResources(currentFavId.value, nextPage)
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
    showNotice(typeof err === 'string' ? err : '加载更多收藏夹曲目失败', 'error')
  } finally {
    isLoadingMore.value = false
  }
}

/** 把用户选择的视频与分P交给播放状态仓库。 */
function handlePlay(video: Video, pageIndex = 0) {
  void player.playVideo(video, pageIndex)
}

/** 打开分P选择器；若视频尚未加载分P列表则自动请求详情补齐。 */
async function handleOpenPages(video: Video | null | undefined) {
  if (!video) return
  selectedVideoForPages.value = video
  isPageModalOpen.value = true

  if (!video.pages || video.pages.length === 0) {
    isLoadingPages.value = true
    try {
      const detailed = await apiGetVideoDetail(video.bvid)
      selectedVideoForPages.value = detailed
    } catch (err) {
      showNotice(typeof err === 'string' ? err : '加载分P列表失败', 'error')
    } finally {
      isLoadingPages.value = false
    }
  }
}

/** 播放弹窗选中的分P并关闭选择器。 */
function handleSelectPage(pageIndex: number) {
  if (selectedVideoForPages.value) {
    void player.playVideo(selectedVideoForPages.value, pageIndex)
    isPageModalOpen.value = false
  }
}

/** 一键缓存目标视频的全部分P并更新缓存占用。 */
async function handleCacheAll(video: Video) {
  showNotice(`正在缓存《${video.title}》的全部分P...`)
  try {
    const count = await apiCacheVideoPages(video, player.quality)
    await refreshCacheList()
    showNotice(`已完成《${video.title}》的 ${count} 个分P缓存`)
  } catch (err) {
    showNotice(typeof err === 'string' ? err : '缓存合集失败', 'error')
  }
}

/** 更新账号展示信息并刷新收藏夹。 */
function handleLoginSuccess(user: UserInfo) {
  userInfo.value = user
  showNotice(`欢迎回来，${user.uname}`)
  void refreshFavFolders()
}

/** 清空账号与收藏夹展示，必要时回到发现页面。 */
function handleLogoutSuccess() {
  userInfo.value = null
  favFolders.value = []
  showNotice('已退出登录并清除本地会话')
  if (currentNav.value.startsWith('fav-')) {
    currentNav.value = 'discover'
  }
}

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
            player.nextTrack()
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

onMounted(async () => {
  // 1. 初始化账号与会话路径
  try {
    userInfo.value = await apiGetUserInfo()
    sessionPath.value = await apiGetSessionPath()
    if (userInfo.value?.isLogin) {
      await refreshFavFolders()
    }
  } catch (e) {
    console.error('加载用户信息失败', e)
  }

  // 2. 初始化缓存统计与持久化搜索历史
  await Promise.all([refreshCacheList(), refreshSearchHistory()])

  // 3. 仅浏览器非 Tauri 预览环境预填首曲演示数据
  if (!isTauri() && searchVideos.value.length > 0) {
    player.currentVideo = searchVideos.value[0]
    player.currentPageIndex = 0
    player.duration = searchVideos.value[0].pages[0]?.duration || 269
  }
})
</script>

<template>
  <div class="flex flex-col h-screen w-screen overflow-hidden bg-[#0e0e11] text-neutral-100 font-sans">
    <!-- 顶部标题栏（支持原生无边框拖拽移动与窗口控制） -->
    <TitleBar
      :active-nav="currentNav"
      :user-name="userInfo?.uname"
      :user-avatar="userInfo?.avatar"
      :search-history="searchHistory"
      @search="handleSearch"
      @remove-history="handleRemoveSearchHistory"
      @clear-history="handleClearSearchHistory"
      @open-account="isAccountOpen = true"
    />

    <!-- 全局状态 / 错误提示条 -->
    <div
      v-if="player.lastError || noticeMsg"
      class="px-4 py-2 text-xs flex items-center justify-between border-b shrink-0"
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
    <div class="flex flex-1 min-h-0 overflow-hidden relative">
      <!-- 左侧边栏 -->
      <Sidebar
        :current-nav="currentNav"
        :fav-folders="favFolders"
        :cached-size-str="formatSize(cachedTotalSize)"
        @change-nav="handleNavChange"
        @refresh-favs="refreshFavFolders"
      />

      <!-- 中间内容滚动区 -->
      <main class="flex-1 overflow-y-auto px-6 py-5 flex flex-col gap-6">
        <!-- 发现 / 搜索结果 -->
        <div v-if="currentNav === 'discover'" class="flex flex-col gap-4">
          <!-- Banner 卡片 -->
          <div class="relative rounded-2xl overflow-hidden p-6 bg-gradient-to-r from-bili-hot/30 via-purple-900/20 to-bili-pink/20 border border-surface-border">
            <div class="relative z-10 flex flex-col gap-2 max-w-lg">
              <span class="text-xs font-semibold uppercase tracking-wider text-bili-hot flex items-center gap-1.5">
                <Sparkles class="w-3.5 h-3.5" />
                哔哩哔哩音乐区精选
              </span>
              <h1 class="text-xl font-bold text-white tracking-wide">
                {{ currentQuery ? `搜索结果: “${currentQuery}”` : '发现海量多P音乐合集与原创MV' }}
              </h1>
              <p class="text-xs text-neutral-400">
                将视频与分P当作歌单随心畅听，流式无缝缓存到本地，零网络延迟播放。
              </p>
            </div>
          </div>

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
            <div class="flex items-center justify-between">
              <h2 class="text-sm font-semibold text-white">
                {{ currentQuery ? '搜索曲目' : '推荐合集' }}
              </h2>
              <span class="text-xs text-neutral-500">已加载 {{ searchVideos.length }} 项结果</span>
            </div>
            <TrackTable
              :videos="searchVideos"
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

        <!-- 本地缓存页 -->
        <div v-else-if="currentNav === 'cache'" class="flex flex-col gap-4">
          <div class="flex items-center justify-between pb-3 border-b border-surface-border">
            <div class="flex flex-col gap-1">
              <div class="flex items-center gap-2">
                <HardDriveDownload class="w-5 h-5 text-bili-hot" />
                <h1 class="text-base font-bold text-white">本地离线缓存</h1>
              </div>
              <span class="text-xs text-neutral-400">
                已缓存 {{ cachedTracks.length }} 首歌曲 · 占用空间 {{ formatSize(cachedTotalSize) }}（离线点播零网络延迟）
              </span>
            </div>
            <button
              v-if="cachedTracks.length > 0"
              class="flex items-center gap-1 text-xs text-neutral-400 hover:text-red-400 transition-colors"
              @click="handleClearCache"
            >
              <Trash2 class="w-3.5 h-3.5" />
              清空全部缓存
            </button>
          </div>
          <div
            v-if="cachedVideos.length === 0"
            class="py-16 text-center text-xs text-neutral-500"
          >
            还没有已缓存的音频，播放任意歌曲即可自动缓存到本地
          </div>
          <TrackTable
            v-else
            :videos="cachedVideos"
            :show-delete="true"
            @play="handlePlay"
            @open-pages="handleOpenPages"
            @delete-item="handleDeleteCachedAt"
          />
        </div>

        <!-- 最近播放 -->
        <div v-else-if="currentNav === 'history'" class="flex flex-col gap-4">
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
            @play="handlePlay"
            @open-pages="handleOpenPages"
            @cache-all="handleCacheAll"
          />
        </div>

        <!-- 收藏夹展示 -->
        <div v-else-if="currentNav.startsWith('fav-')" class="flex flex-col gap-4">
          <div class="flex items-center justify-between pb-3 border-b border-surface-border">
            <div class="flex items-center gap-2">
              <FolderHeart class="w-5 h-5 text-bili-hot" />
              <h1 class="text-base font-bold text-white">{{ currentFavTitle }}</h1>
            </div>
            <span class="text-xs text-neutral-400">已加载 {{ favFolderVideos.length }} 首歌曲</span>
          </div>
          <div v-if="isSearching" class="py-12 flex flex-col items-center justify-center gap-2 text-neutral-400">
            <Loader2 class="w-6 h-6 animate-spin text-bili-hot" />
            <span class="text-xs">正在拉取收藏夹歌曲...</span>
          </div>
          <template v-else>
            <TrackTable
              :videos="favFolderVideos"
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
      <QueueDrawer />
    </div>

    <!-- 底部吸底播放条 -->
    <PlayerBar @open-pages="handleOpenPages(player.currentVideo)" />

    <!-- 多P选择弹窗 -->
    <PageSelectModal
      :video="selectedVideoForPages"
      :is-open="isPageModalOpen"
      :loading="isLoadingPages"
      @close="isPageModalOpen = false"
      @select-page="handleSelectPage"
    />

    <!-- 账号登录弹窗 -->
    <AccountModal
      :is-open="isAccountOpen"
      :user-info="userInfo"
      :session-path="sessionPath"
      @close="isAccountOpen = false"
      @login-success="handleLoginSuccess"
      @logout-success="handleLogoutSuccess"
    />
  </div>
</template>
