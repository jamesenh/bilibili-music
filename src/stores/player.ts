/**
 * 集中管理播放队列、本地与云存储音频播放，以及本机缓存开播通知与切歌隔离。
 *
 * 切歌安全机制：每次调用 `playVideo` 都会递增 `activePlayToken` 并取消后端未完成的
 * 解析/下载任务，所有异步阶段返回后先校验令牌，防止旧请求的回调污染当前播放状态。
 */
import { defineStore } from 'pinia'
import { ref, computed, watch, nextTick, onScopeDispose } from 'vue'
import { convertFileSrc } from '@tauri-apps/api/core'
import type { Video, Page, PlayMode, AudioQuality, CachedTrackItem, QueueItem, Preferences } from '@/types/music'
import {
  isTauri,
  apiGetVideoDetail,
  apiResolveAudio,
  apiResolveR2Audio,
  apiCancelResolveAudio,
  apiRecordHistory,
  apiReportDecodeError,
  apiLoadPreferences,
  apiSavePreferences,
} from '@/services/tauriBridge'
import { createPlaylistQueue, decideNextTrack, decidePrevTrack } from '@/utils/playbackLogic'
import { playbackQuality } from '@/utils/playlists'

/** 将未知异常收敛为可读的中文错误提示文本。 */
function formatErrorMessage(err: unknown, fallback: string): string {
  if (typeof err === 'string' && err.trim()) return err
  if (err instanceof Error && err.message.trim()) return err.message
  return fallback
}

/** 共享窗口和系统控件的播放状态，只有成功开播的本机音频会触发缓存通知。 */
export const usePlayerStore = defineStore('player', () => {
  // 当前播放
  const currentVideo = ref<Video | null>(null)
  const currentPageIndex = ref<number>(0)
  const quality = ref<AudioQuality>(30280)
  const actualQualityId = ref<number | null>(null)
  const isResolving = ref<boolean>(false)
  const lastError = ref<string>('')
  const lastCacheUpdatedAt = ref<number>(0)
  /** 本次成功开播的纯文件名和分 P 曲名，每次重新点播都发布新快照，初始为空。 */
  const lastPlayedCache = ref<Pick<CachedTrackItem, 'fileName' | 'title'> | null>(null)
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
  /** 本次运行的暂停计划，空值表示关闭，track 表示本首结束，数字为到期 Unix 毫秒数。 */
  const sleepTimer = ref<'track' | number | null>(null)
  /** 只保留最后一次设置的到期回调，切换计划或销毁仓库时撤销。 */
  let sleepTimeout: ReturnType<typeof setTimeout> | undefined
  /** 同一音源可能快速暂停再恢复，用序号排除上一次 play() 延迟返回的错误。 */
  let resumeAttempt = 0
  /** 暂停指令与自然结束可能在同一轮到达，暂停后禁止排队中的 ended 事件继续切歌。 */
  let pausedByControl = false
  /** 滑块降到零后可直接用静音键恢复上一次可听音量。 */
  let audibleVolume = volume.value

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

  /** 只将桌面端授权的本地资源交给音频元素，不向 WebView 下发云盘凭据或远端地址。 */
  const audioElement = typeof Audio !== 'undefined' ? new Audio() : null

  if (audioElement) {
    audioElement.volume = volume.value
    audioElement.muted = isMuted.value

    audioElement.addEventListener('timeupdate', () => {
      if (!currentVideo.value || !audioElement.src) return
      currentTime.value = audioElement.currentTime
      // 隐藏窗口后 WebView 可能节流定时器，播放事件也检查实际截止时间。
      checkSleepDeadline()
    })

    audioElement.addEventListener('loadedmetadata', () => {
      if (!currentVideo.value || !audioElement.src) return
      if (audioElement.duration && !isNaN(audioElement.duration) && isFinite(audioElement.duration)) {
        duration.value = audioElement.duration
        // 旧版云端对象可能未保存时长，等解码器读出实际时长后再排除已播完的位置。
        if (currentVideo.value.r2Id && restored?.lastBvid === currentVideo.value.bvid &&
          restored.lastCid === currentPage.value?.cid) {
          const resume = restored.lastPositionMs / 1000
          if (resume > 0 && resume < duration.value) seek(resume)
        }
      }
    })

    audioElement.addEventListener('ended', onTrackEnded)

    audioElement.addEventListener('play', () => {
      if (audioElement.src && !audioElement.paused) isPlaying.value = true
    })

    audioElement.addEventListener('pause', () => {
      if (audioElement.paused) isPlaying.value = false
    })

    audioElement.addEventListener('error', () => {
      // 清空 src 触发的空错误不向用户报错
      if (!currentVideo.value || !audioElement.src) return
      isPlaying.value = false
      if (currentVideo.value.r2Id) {
        resetFailedR2Source()
        return
      }
      void apiReportDecodeError().catch(() => {})
      lastError.value = '本地音频解码或读取失败，请确认缓存文件与资产协议授权正常'
    })
  }

  // 实时同步音量与静音到原生音频元素
  watch(volume, (val) => {
    const clamped = Math.max(0, Math.min(1, val))
    if (clamped > 0) audibleVolume = clamped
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

  /** 歌单快照仅含一个分 P，仍优先显示该分 P 的曲名。 */
  const displayTitle = computed(() => currentPage.value?.part || currentVideo.value?.title || '未播放')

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

  /** 释放旧音源，防止切歌或取消授权后再次按播放键恢复已经失效的地址。 */
  function releaseAudio(): void {
    if (!audioElement || !isTauri()) return
    audioElement.pause()
    audioElement.removeAttribute('src')
    audioElement.load()
  }

  /** 命令只返回安全的中文提示，WebView 原生异常可能携带请求详情，不能原样显示。 */
  function resetFailedR2Source(error?: unknown): void {
    releaseAudio()
    lastError.value = typeof error === 'string' && error.trim() ? error : '云存储（R2）音频读取或解码失败，请检查网络和音频格式后重试'
  }

  /** 云盘快照必须自带完整标识和单曲，阻止残缺的云盘数据落入 B 站详情或音轨接口。 */
  function canPlaySource(video: Video): boolean {
    if (video.r2Id === undefined && !video.bvid.startsWith('R2')) return true
    if (!video.r2Id?.trim() || video.pages?.length !== 1) {
      lastError.value = '云存储曲目信息不完整，请刷新列表'
      return false
    }
    if (!isTauri() || !audioElement) {
      lastError.value = '请在桌面客户端播放云存储曲目'
      return false
    }
    return true
  }

  /**
   * 按音源分别请求云端对象或解析 B 站分 P，通过授权协议开播后通知本机缓存订阅者。
   * 若中途用户再次切歌，本轮滞后结果会被静默丢弃。
   * @param video 视频详情、单分 P 快照、云盘单曲或待补详情的 B 站列表项。
   * @param pageIndex 视频内从零开始的数组下标，单分 P 快照始终传 0。
   * @param followPage 已确定队列入口时跳过入队，避免重排歌单或插入合集中的后续分 P。
   * @param overrideQuality 手动选择的音质标识，为空时沿用缓存档位或播放偏好。
   */
  async function playVideo(video: Video, pageIndex = 0, followPage = false, overrideQuality?: number): Promise<void> {
    if (!canPlaySource(video)) return
    const token = ++activePlayToken
    pausedByControl = false
    lastError.value = ''
    isPlaying.value = false
    // “本首播完”只针对设置时的分 P，主动换曲就取消，重选本首音质则保留。
    if (sleepTimer.value === 'track' &&
      (currentVideo.value?.bvid !== video.bvid || currentPage.value?.cid !== video.pages[pageIndex]?.cid)) {
      setSleepTimer(null)
    }

    // 切歌前立即暂停旧音频并通知后端取消上一轮下载，避免旧声道串音或继续占带宽
    releaseAudio()
    // 先发取消请求，已有详情的曲目可同步更新选中位置，避免快速切歌沿用旧合集的分 P。
    const cancelling = isTauri() ? apiCancelResolveAudio().catch(() => {}) : undefined

    let targetVideo = video

    // 1. 如果分P未获取（如搜索结果或收藏夹直接点击），先补全真实分P与 cid
    if (!targetVideo.pages || targetVideo.pages.length === 0) {
      // 旧云盘来源已释放，此时断开云盘也不应取消新曲目的 B 站详情查询。
      if (currentVideo.value?.r2Id) {
        currentVideo.value = null
        currentTime.value = 0
        duration.value = 0
      }
      isResolving.value = true
      try {
        // 详情需要额外接口请求，快速切歌时先排除已失效的选择。
        if (cancelling) await cancelling
        if (!isCurrentToken(token)) return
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
    actualQualityId.value = null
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

    // 2. 云盘只向命令传递不透明标识，两种来源都只播放后端授权的资源。
    if (isTauri() && audioElement) {
      isResolving.value = true
      try {
        // 解析必须等上一次取消完成，否则可能误取消新曲目。
        await cancelling
        if (!isCurrentToken(token)) return
        const resolved = targetVideo.r2Id
          ? await apiResolveR2Audio(targetVideo.r2Id)
          : await apiResolveAudio(targetVideo, safePageIndex, overrideQuality ?? playbackQuality(targetVideo, quality.value))
        if (!isCurrentToken(token)) return
        if (!resolved) {
          // 后端因新切歌已取消当前任务，静默结束
          return
        }

        if ('protocol' in resolved) {
          audioElement.src = convertFileSrc(resolved.localPath, resolved.protocol)
          audioElement.currentTime = 0
        } else {
          actualQualityId.value = resolved.qualityId
          audioElement.src = convertFileSrc(resolved.localPath)
          // 只对本次启动首次点播且分P完全匹配的曲目续播，已经结束的曲目从头播放。
          const resume = restored?.lastBvid === targetVideo.bvid && restored.lastCid === targetPage.cid
            ? restored.lastPositionMs / 1000 : 0
          audioElement.currentTime = resume < targetPage.duration ? resume : 0
        }
        currentTime.value = audioElement.currentTime
        await audioElement.play()

        if (!isCurrentToken(token)) {
          return
        }

        restored = null
        isPlaying.value = !audioElement.paused
        // 云盘曲目没有可供 B 站重新解析的 bvid、cid，不写入该曲库的历史或缓存索引。
        if ('protocol' in resolved) return
        // 播放成功和缓存落盘是不同事件。缓存命中也可触发自动上传，解析失败、迟到或已暂停均不触发。
        // 只传递文件名，由桌面端按曲库重新核对，绝不把本地绝对路径作为上传参数。
        const fileName = resolved.localPath.split(/[\\/]/).pop()
        if (fileName && isPlaying.value && !audioElement.error) {
          lastPlayedCache.value = { fileName, title: targetPage.part || targetVideo.title }
        }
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
        if (targetVideo.r2Id) resetFailedR2Source(err)
        else lastError.value = formatErrorMessage(err, '音频解析或播放失败')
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

  /**
   * 以本地歌单或云盘列表的独立快照替换队列，从指定曲目开始播放。
   * @param tracks 已按列表顺序排列的单曲，空或无效时保留原播放。
   * @param startIndex 零起始的歌单行号，默认首曲，越界或非整数时不切歌。
   */
  async function playPlaylist(tracks: Video[], startIndex = 0): Promise<void> {
    if (!Number.isInteger(startIndex) || startIndex < 0 || startIndex >= tracks.length) return
    if (!tracks.every(canPlaySource)) return
    const items = createPlaylistQueue(tracks)
    if (!items.length) {
      lastError.value = '歌单曲目信息有误，请重新打开歌单'
      return
    }
    // 不调用 clearQueue，以便首次点播同一分 P 时仍能恢复上次位置。
    queue.value = items
    currentIndex.value = startIndex
    await playVideo(items[startIndex].video, 0, true)
  }

  /** 切换 B 站期望音质，云盘对象没有备选音轨，保持当前播放位置。 */
  function setQuality(newQuality: AudioQuality): void {
    quality.value = newQuality
    if (currentVideo.value && !currentVideo.value.r2Id && isTauri()) {
      void playVideo(currentVideo.value, currentPageIndex.value, true, newQuality)
    }
  }

  /** 系统播放键可能重复发送同一指令，已在播放时不反向切到暂停。 */
  function play(): void {
    if (isResolving.value) return
    pausedByControl = false
    if (!currentVideo.value) {
      const first = queue.value[0]
      if (first) void playVideo(first.video, first.pageIndex)
      return
    }
    if (!audioElement || !isTauri()) {
      if (duration.value > 0 && currentTime.value >= duration.value) seek(0)
      isPlaying.value = true
      return
    }
    if (!audioElement.src) {
      void playVideo(currentVideo.value, currentPageIndex.value, true)
      return
    }
    if (!audioElement.paused) return
    const token = activePlayToken
    const attempt = ++resumeAttempt
    void audioElement.play().catch(() => {
      if (isCurrentToken(token) && attempt === resumeAttempt) {
        isPlaying.value = false
        lastError.value = '恢复播放失败，请重新点播当前曲目'
      }
    })
  }

  /** 暂停音频，定时到期时也要阻止尚未完成的点播在稍后自动开声。 */
  function pause(): void {
    resumeAttempt++
    pausedByControl = true
    if (isResolving.value) {
      activePlayToken++
      isResolving.value = false
      // 等待首次开声时可能已有协议地址，取消会让授权同步失效，恢复时必须重新解析。
      if (currentVideo.value?.r2Id) releaseAudio()
      if (isTauri()) void apiCancelResolveAudio().catch(() => {})
    }
    if (audioElement && isTauri()) audioElement.pause()
    isPlaying.value = false
  }

  /** 根据音频元素的即时状态切换，避免在 play 和 pause 事件送达前连续按键失效。 */
  function togglePlay(): void {
    if (isResolving.value) return
    if (audioElement && isTauri() ? !audioElement.paused : isPlaying.value) pause()
    else play()
  }

  /** 音量按整数百分点调整，向上调节时即使已到上限也能解除静音。 */
  function adjustVolume(points: number): void {
    const percent = Math.round(volume.value * 100) + points
    volume.value = Math.min(100, Math.max(0, percent)) / 100
    if (points > 0) isMuted.value = false
  }

  /** 静音时保留滑块数值，零音量下恢复上次可听音量。 */
  function toggleMute(): void {
    if (!volume.value) {
      volume.value = audibleVolume
      isMuted.value = false
    } else {
      isMuted.value = !isMuted.value
    }
  }

  /** 应对电脑休眠和后台计时延迟，到期只暂停一次，避免影响用户手动恢复。 */
  function checkSleepDeadline(): boolean {
    if (typeof sleepTimer.value !== 'number' || Date.now() < sleepTimer.value) return false
    setSleepTimer(null)
    pause()
    return true
  }

  /**
   * 设置一次性定时暂停，保留队列和续播位置，应用重启后不恢复旧计划。
   * @param option 从现在起的分钟数、当前分 P 播完，或传 null 取消。
   */
  function setSleepTimer(option: 'track' | 15 | 30 | 60 | null): void {
    if (option === 'track' && (!currentPage.value || isResolving.value)) return
    clearTimeout(sleepTimeout)
    if (typeof option === 'number') {
      const delay = option * 60_000
      sleepTimer.value = Date.now() + delay
      sleepTimeout = setTimeout(checkSleepDeadline, delay)
    } else {
      sleepTimer.value = option
    }
  }
  onScopeDispose(() => clearTimeout(sleepTimeout))

  /** 在当前视频中选择零起始的分P索引并立即播放。 */
  function setPage(index: number) {
    if (!currentVideo.value) return
    void playVideo(currentVideo.value, index)
  }

  /** 按切歌决策执行重播、切分P、切队列或停止。 */
  function applyDecision(decision: ReturnType<typeof decideNextTrack>) {
    if (decision.kind === 'replay') {
      seek(0)
      play()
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

  /** 自然播完优先兑现本首暂停，再按循环模式推进，预览和桌面共用相同的结束决策。 */
  function onTrackEnded(): void {
    if (!currentVideo.value || pausedByControl || isResolving.value || checkSleepDeadline()) return
    if (sleepTimer.value === 'track') {
      setSleepTimer(null)
      pause()
      return
    }
    advanceTrack(true)
  }

  /** 尚未开始播放时从队首开始，避免按下一首直接跳过第一项。 */
  function nextTrack(): void {
    if (!currentVideo.value) return play()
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

  /** 取消尚未完成的点播并释放当前音频来源，不改变剩余队列。 */
  function clearCurrentTrack(): void {
    activePlayToken++
    setSleepTimer(null)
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
    releaseAudio()
  }

  /** 切换或断开云盘时撤销旧来源，保留普通队列的顺序和正在播放的 B 站分 P。 */
  function clearR2Tracks(): void {
    if (currentVideo.value?.r2Id) clearCurrentTrack()
    const selected = queue.value[currentIndex.value]
    queue.value = queue.value.filter(item => !item.video.r2Id)
    currentIndex.value = selected ? queue.value.indexOf(selected) : -1
  }

  /** 清空全部来源的队列并停止播放。 */
  function clearQueue(): void {
    queue.value = []
    clearCurrentTrack()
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
    lastPlayedCache,
    lastHistoryUpdatedAt,
    currentTime,
    duration,
    volume,
    isMuted,
    playMode,
    displayTitle,
    displayArtist,
    displayCover,
    sleepTimer,
    setSleepTimer,
    onTrackEnded,
    play,
    pause,
    adjustVolume,
    toggleMute,
    clearError,
    playVideo,
    playPlaylist,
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
    clearR2Tracks,
    clearQueue,
  }
})
