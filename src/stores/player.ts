/**
 * 集中管理播放队列、本地音频播放与切歌并发隔离。
 *
 * 切歌安全机制：每次调用 `playVideo` 都会递增 `activePlayToken` 并取消后端未完成的
 * 解析/下载任务，所有异步阶段返回后先校验令牌，防止旧请求的回调污染当前播放状态。
 */
import { defineStore } from 'pinia'
import { ref, computed, watch, nextTick } from 'vue'
import { convertFileSrc } from '@tauri-apps/api/core'
import type { Video, Page, PlayMode, AudioQuality, QueueItem, Preferences } from '@/types/music'
import {
  isTauri,
  apiGetVideoDetail,
  apiResolveAudio,
  apiCancelResolveAudio,
  apiRecordHistory,
  apiReportDecodeError,
  apiLoadPreferences,
  apiSavePreferences,
} from '@/services/tauriBridge'
import { decideNextTrack, decidePrevTrack } from '@/utils/playbackLogic'

/** 将未知异常收敛为可读的中文错误提示文本。 */
function formatErrorMessage(err: unknown, fallback: string): string {
  if (typeof err === 'string' && err.trim()) return err
  if (err instanceof Error && err.message.trim()) return err.message
  return fallback
}

export const usePlayerStore = defineStore('player', () => {
  // 当前播放
  const currentVideo = ref<Video | null>(null)
  const currentPageIndex = ref<number>(0)
  const quality = ref<AudioQuality>(30280)
  const actualQualityId = ref<number | null>(null)
  const isResolving = ref<boolean>(false)
  const lastError = ref<string>('')
  const lastCacheUpdatedAt = ref<number>(0)
  /** 历史入库后通知首页更新，避免先刷新再写入导致缺少第一条。 */
  const lastHistoryUpdatedAt = ref(0)

  // 切歌世代令牌：每次切歌或清空队列单调递增，隔离旧异步回调
  let activePlayToken = 0

  // 播放队列
  const queue = ref<QueueItem[]>([])
  const currentIndex = ref<number>(-1)
  const isQueueOpen = ref<boolean>(false)

  // 播放状态
  const isPlaying = ref<boolean>(false)
  const currentTime = ref<number>(0)
  const duration = ref<number>(0)
  const volume = ref<number>(0.8)
  const isMuted = ref<boolean>(false)
  const playMode = ref<PlayMode>('list_loop')

  let restored: Preferences | null = null
  let preferencesReady = false
  let saveChain = Promise.resolve()
  let pendingSave: ReturnType<typeof setTimeout> | undefined

  /** 先恢复旧版设置再启动监听，避免启动默认值覆盖用户配置。 */
  async function initPreferences() {
    if (!isTauri() || preferencesReady) return
    try {
      restored = await apiLoadPreferences()
      if (!restored) return
      volume.value = restored.volume / 100
      isMuted.value = restored.muted
      playMode.value = restored.playMode
      quality.value = restored.quality
      await nextTick()
      preferencesReady = true
    } catch {
      lastError.value = '读取播放设置失败，本次使用默认设置'
    }
  }

  /** 顺序写盘，关闭窗口前可等待最后一条快照，避免旧位置迟到覆盖。 */
  function flushPreferences() {
    clearTimeout(pendingSave)
    if (!preferencesReady) return saveChain
    const snapshot: Preferences = {
      volume: Math.round(volume.value * 100),
      muted: isMuted.value,
      playMode: playMode.value,
      quality: quality.value,
      lastBvid: currentVideo.value?.bvid ?? restored?.lastBvid ?? '',
      lastCid: currentPage.value?.cid ?? restored?.lastCid ?? 0,
      lastPositionMs: currentVideo.value
        ? Math.max(0, Math.round(currentTime.value * 1000))
        : restored?.lastPositionMs ?? 0,
    }
    saveChain = saveChain.then(() => apiSavePreferences(snapshot)).catch(() => {
      lastError.value = '保存播放设置失败，请检查配置文件和目录权限'
    })
    return saveChain
  }

  // 拖动时合并连续写入，正常播放每五秒记录一次，暂停与退出时另存最后位置。
  watch([volume, isMuted, playMode, quality, isPlaying, currentVideo, () => Math.floor(currentTime.value / 5)], () => {
    if (!preferencesReady) return
    clearTimeout(pendingSave)
    pendingSave = setTimeout(flushPreferences, 250)
  })

  // HTML5 Audio 原生实例（在 Tauri 中播放经 asset:// 授权的本地缓存 .m4a 文件）
  const audioElement = typeof Audio !== 'undefined' ? new Audio() : null

  if (audioElement) {
    audioElement.volume = volume.value
    audioElement.muted = isMuted.value

    audioElement.addEventListener('timeupdate', () => {
      if (currentVideo.value && audioElement.src) currentTime.value = audioElement.currentTime
    })

    audioElement.addEventListener('loadedmetadata', () => {
      if (audioElement.duration && !isNaN(audioElement.duration) && isFinite(audioElement.duration)) {
        duration.value = audioElement.duration
      }
    })

    audioElement.addEventListener('ended', () => {
      if (currentVideo.value && !isResolving.value) advanceTrack(true)
    })

    audioElement.addEventListener('play', () => {
      isPlaying.value = true
    })

    audioElement.addEventListener('pause', () => {
      isPlaying.value = false
    })

    audioElement.addEventListener('error', () => {
      // 清空 src 触发的空错误不向用户报错
      if (!currentVideo.value || !audioElement.src) return
      isPlaying.value = false
      void apiReportDecodeError().catch(() => {})
      lastError.value = '本地音频解码或读取失败，请确认缓存文件与资产协议授权正常'
    })
  }

  // 实时同步音量与静音到原生音频元素
  watch(volume, (val) => {
    const clamped = Math.max(0, Math.min(1, val))
    if (audioElement) {
      audioElement.volume = clamped
    }
    if ((!restored || preferencesReady) && clamped > 0 && isMuted.value) {
      isMuted.value = false
    }
  })

  watch(isMuted, (muted) => {
    if (audioElement) {
      audioElement.muted = muted
    }
  })

  // 当前分P对象（分P铁律：时长和 cid 一律取分P自身）
  const currentPage = computed<Page | null>(() => {
    if (!currentVideo.value || !currentVideo.value.pages.length) return null
    return currentVideo.value.pages[currentPageIndex.value] || currentVideo.value.pages[0]
  })

  // 显示标题
  const displayTitle = computed(() => {
    if (!currentVideo.value) return '未播放'
    const page = currentPage.value
    if (page && currentVideo.value.pages.length > 1) {
      return page.part || currentVideo.value.title
    }
    return currentVideo.value.title
  })

  // 显示UP主
  const displayArtist = computed(() => {
    return currentVideo.value?.ownerName || 'Bilibili Music'
  })

  // 封面
  const displayCover = computed(() => {
    return currentVideo.value?.pic || ''
  })

  /** 清除界面错误提示。 */
  function clearError() {
    lastError.value = ''
  }

  /** 判断某轮异步播放任务是否仍是当前最新请求。 */
  function isCurrentToken(token: number): boolean {
    return token === activePlayToken
  }

  /**
   * 补全分P、更新队列并解析本地音频后开播。
   * 若中途用户再次切歌，本轮滞后结果会被静默丢弃。
   */
  async function playVideo(video: Video, pageIndex = 0, followPage = false, overrideQuality?: number) {
    const token = ++activePlayToken
    lastError.value = ''

    // 切歌前立即暂停旧音频并通知后端取消上一轮下载，避免旧声道串音或继续占带宽
    if (audioElement && isTauri()) {
      audioElement.pause()
      // 新曲解析失败时也不能让恢复播放按钮重新播出旧曲。
      audioElement.removeAttribute('src')
      audioElement.load()
    }
    if (isTauri()) {
      await apiCancelResolveAudio().catch(() => {})
      if (!isCurrentToken(token)) return
    }

    let targetVideo = video

    // 1. 如果分P未获取（如搜索结果或收藏夹直接点击），先补全真实分P与 cid
    if (!targetVideo.pages || targetVideo.pages.length === 0) {
      isResolving.value = true
      try {
        const detailed = await apiGetVideoDetail(video.bvid)
        if (!isCurrentToken(token)) return
        targetVideo = detailed
      } catch (err) {
        if (!isCurrentToken(token)) return
        isResolving.value = false
        lastError.value = formatErrorMessage(err, '获取视频分P信息失败')
        return
      }
    }

    if (!isCurrentToken(token)) return

    if (!targetVideo.pages.length) {
      isResolving.value = false
      lastError.value = '该视频未返回可播放的分P信息'
      return
    }

    const safePageIndex = Math.max(0, Math.min(pageIndex, targetVideo.pages.length - 1))
    const targetPage = targetVideo.pages[safePageIndex]

    currentVideo.value = targetVideo
    currentPageIndex.value = safePageIndex
    duration.value = targetPage.duration || 0
    currentTime.value = 0

    // 合集内部自动切P时保留队列入口；否则末P会回到刚插入的上一P。
    if (!followPage) {
      const id = `${targetVideo.bvid}_${targetPage.cid}`
      const item = { id, video: targetVideo, pageIndex: safePageIndex }
      // 搜索和收藏夹的待补详情项代表首P，补齐后须原位替换。
      const pending = targetPage.page === 1 ? queue.value.findIndex(q => q.id === `${targetVideo.bvid}_0`) : -1
      const existing = queue.value.findIndex(q => q.id === id)
      if (existing >= 0) {
        queue.value[existing] = item
        if (pending >= 0) queue.value.splice(pending, 1)
        currentIndex.value = queue.value.findIndex(q => q.id === id)
      } else if (pending >= 0) {
        queue.value[pending] = item
        currentIndex.value = pending
      } else {
        queue.value.unshift(item)
        currentIndex.value = 0
      }
    }

    // 2. 解析/下载到本地缓存并通过 asset:// 播放本地文件
    if (isTauri() && audioElement) {
      isResolving.value = true
      try {
        const resolved = await apiResolveAudio(targetVideo, safePageIndex, overrideQuality ?? targetVideo.cachedQuality ?? quality.value)
        if (!isCurrentToken(token)) return
        if (!resolved) {
          // 后端因新切歌已取消当前任务，静默结束
          return
        }

        actualQualityId.value = resolved.qualityId
        const assetUrl = convertFileSrc(resolved.localPath)
        audioElement.src = assetUrl
        // 只对本次启动首次点播且分P完全匹配的曲目续播，已经结束的曲目从头播放。
        const resume = restored?.lastBvid === targetVideo.bvid && restored.lastCid === targetPage.cid
          ? restored.lastPositionMs / 1000 : 0
        audioElement.currentTime = resume < targetPage.duration ? resume : 0
        currentTime.value = audioElement.currentTime
        await audioElement.play()

        if (!isCurrentToken(token)) {
          return
        }

        restored = null
        isPlaying.value = true
        if (!resolved.fromCache) {
          lastCacheUpdatedAt.value = Date.now()
        }

        // 记录播放历史（失败不影响播放）
        void apiRecordHistory({
          bvid: targetVideo.bvid,
          cid: targetPage.cid,
          pageIndex: targetPage.page || safePageIndex + 1,
          title: targetVideo.title,
          part: targetPage.part || '',
          artist: targetVideo.ownerName,
          cover: targetVideo.pic,
          duration: targetPage.duration || duration.value,
          playedAt: Date.now(),
        }).then(() => { lastHistoryUpdatedAt.value++ }).catch(() => {})
      } catch (err) {
        if (!isCurrentToken(token)) return
        isPlaying.value = false
        lastError.value = formatErrorMessage(err, '音频解析或播放失败')
      } finally {
        if (isCurrentToken(token)) {
          isResolving.value = false
        }
      }
    } else {
      isResolving.value = false
      isPlaying.value = true
    }
  }

  /** 切换期望音质；若当前已有曲目在播放则立即按新音质重新解析播放。 */
  function setQuality(newQuality: AudioQuality) {
    quality.value = newQuality
    if (currentVideo.value && isTauri()) {
      void playVideo(currentVideo.value, currentPageIndex.value, true, newQuality)
    }
  }

  /** 切换播放/暂停状态；尚未选歌时自动播放队列首项。 */
  function togglePlay() {
    if (!currentVideo.value && queue.value.length > 0) {
      const first = queue.value[0]
      void playVideo(first.video, first.pageIndex)
      return
    }

    if (!currentVideo.value || isResolving.value) return
    if (audioElement && isTauri()) {
      if (!audioElement.src && currentVideo.value) {
        void playVideo(currentVideo.value, currentPageIndex.value)
        return
      }
      if (audioElement.paused) {
        void audioElement.play().catch((err) => {
          lastError.value = formatErrorMessage(err, '恢复播放失败')
        })
      } else {
        audioElement.pause()
      }
    } else {
      isPlaying.value = !isPlaying.value
    }
  }

  /** 在当前视频中选择零起始的分P索引并立即播放。 */
  function setPage(index: number) {
    if (!currentVideo.value) return
    void playVideo(currentVideo.value, index)
  }

  /** 按切歌决策执行重播、切分P、切队列或停止。 */
  function applyDecision(decision: ReturnType<typeof decideNextTrack>) {
    if (decision.kind === 'replay') {
      seek(0)
      if (audioElement && isTauri()) {
        void audioElement.play().catch(() => {})
      } else {
        isPlaying.value = true
      }
      return
    }
    if (decision.kind === 'page') {
      if (currentVideo.value) void playVideo(currentVideo.value, decision.pageIndex, true)
      return
    }
    if (decision.kind === 'queue') {
      const target = queue.value[decision.queueIndex]
      if (target) {
        currentIndex.value = decision.queueIndex
        void playVideo(target.video, target.pageIndex)
      }
      return
    }
    isPlaying.value = false
  }

  /** 执行切到下一首，区分自然播放完毕与用户主动点击。 */
  function advanceTrack(autoEnded: boolean) {
    const decision = decideNextTrack({
      playMode: playMode.value,
      autoEnded,
      currentPageIndex: currentPageIndex.value,
      totalPages: currentVideo.value?.pages.length || 0,
      currentQueueIndex: currentIndex.value,
      queueLength: queue.value.length,
    })
    applyDecision(decision)
  }

  /** 手动点击下一首。 */
  function nextTrack() {
    advanceTrack(false)
  }

  /** 已播放超过三秒时回到开头，否则回退分P或队列项。 */
  function prevTrack() {
    const decision = decidePrevTrack({
      currentTime: currentTime.value,
      currentPageIndex: currentPageIndex.value,
      currentQueueIndex: currentIndex.value,
      queueLength: queue.value.length,
    })
    applyDecision(decision)
  }

  let beforeShuffle: PlayMode = 'sequence'

  /** 使用独立随机键，关闭时回到刚才的顺序或循环模式。 */
  function toggleShuffle() {
    if (playMode.value === 'shuffle') playMode.value = beforeShuffle
    else {
      beforeShuffle = playMode.value
      playMode.value = 'shuffle'
    }
  }

  /** 循环键在列表循环、单曲循环和顺序播放间切换。 */
  function toggleRepeat() {
    if (playMode.value === 'list_loop') playMode.value = 'single_loop'
    else if (playMode.value === 'single_loop') playMode.value = 'sequence'
    else playMode.value = 'list_loop'
  }

  /** 在顺序、列表循环、单曲循环和随机模式间轮换。 */
  function togglePlayMode() {
    const modes: PlayMode[] = ['sequence', 'list_loop', 'single_loop', 'shuffle']
    const curIdx = modes.indexOf(playMode.value)
    playMode.value = modes[(curIdx + 1) % modes.length]
  }

  /** 将播放位置限制在当前曲目时长内并同步原生音频元素。 */
  function seek(time: number) {
    const target = Math.max(0, Math.min(time, duration.value || 0))
    currentTime.value = target
    if (audioElement && isTauri()) {
      audioElement.currentTime = target
    }
  }

  /** 按视频与 cid 去重后把指定分P追加到队列。 */
  function addToQueue(video: Video, pageIndex = 0) {
    const cid = video.pages[pageIndex]?.cid || 0
    // 缓存行只暴露一个分P，数组下标0并不意味着它就是合集的第一首。
    const firstPage = video.pages[pageIndex]?.page === 1
    if (!cid && queue.value.some(q => q.video.bvid === video.bvid && q.video.pages[q.pageIndex]?.page === 1)) return
    const placeholder = queue.value.findIndex(q => q.id === `${video.bvid}_0`)
    if (firstPage && placeholder >= 0) {
      queue.value[placeholder] = { id: `${video.bvid}_${cid}`, video, pageIndex }
      return
    }
    const itemId = `${video.bvid}_${cid}`
    if (queue.value.some((i: QueueItem) => i.id === itemId)) return
    queue.value.push({ id: itemId, video, pageIndex })
  }

  /** 清空队列、取消在飞解析任务并释放当前音频来源。 */
  function clearQueue() {
    activePlayToken++
    queue.value = []
    restored = null
    currentVideo.value = null
    currentPageIndex.value = 0
    actualQualityId.value = null
    duration.value = 0
    currentTime.value = 0
    lastError.value = ''
    currentIndex.value = -1
    isPlaying.value = false
    isResolving.value = false
    if (isTauri()) {
      void apiCancelResolveAudio().catch(() => {})
    }
    if (audioElement && isTauri()) {
      audioElement.pause()
      audioElement.removeAttribute('src')
      audioElement.load()
    }
  }

  return {
    initPreferences,
    flushPreferences,
    currentVideo,
    currentPageIndex,
    currentPage,
    quality,
    actualQualityId,
    queue,
    currentIndex,
    isQueueOpen,
    isPlaying,
    isResolving,
    lastError,
    lastCacheUpdatedAt,
    lastHistoryUpdatedAt,
    currentTime,
    duration,
    volume,
    isMuted,
    playMode,
    displayTitle,
    displayArtist,
    displayCover,
    clearError,
    playVideo,
    setQuality,
    togglePlay,
    setPage,
    nextTrack,
    prevTrack,
    togglePlayMode,
    toggleShuffle,
    toggleRepeat,
    seek,
    addToQueue,
    clearQueue,
  }
})
