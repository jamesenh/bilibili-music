/**
 * 播放队列切歌与模式决策纯函数，不依赖 DOM、Pinia 或 Tauri，便于独立单测。
 */
import type { PlayMode, QueueItem, Video } from '@/types/music'

/**
 * 按本地歌单的顺序复制曲目，避免之后编辑歌单时改动正在播放的队列。
 * @param tracks 曲库返回的单分 P 快照，同一视频可对应多首不同 cid 的歌曲。
 * @returns 空歌单、无效分 P 或重复曲目返回空数组，避免跳过错误行后错播其他位置。
 */
export function createPlaylistQueue(tracks: Video[]): QueueItem[] {
  const items: QueueItem[] = []
  const seen = new Set<string>()
  for (const video of tracks) {
    const page = video.pages[0]
    if (!video.bvid.trim() || video.pages.length !== 1 || !page ||
      !Number.isSafeInteger(page.cid) || page.cid <= 0 ||
      !Number.isSafeInteger(page.page) || page.page <= 0 ||
      !Number.isSafeInteger(page.duration) || page.duration < 0) return []

    const id = `${video.bvid}_${page.cid}`
    if (seen.has(id)) return []
    seen.add(id)
    // 快照仅含被选中的一首，数组下标始终为 0，原始分 P 序号留给历史和缓存。
    items.push({ id, video: { ...video, duration: page.duration, pages: [{ ...page }] }, pageIndex: 0 })
  }
  return items
}

/** 描述切歌后的下一步动作。 */
export type NextTrackDecision =
  | { kind: 'replay' }
  | { kind: 'page'; pageIndex: number }
  | { kind: 'queue'; queueIndex: number }
  | { kind: 'stop' }

/** 计算下一首目标；区分自动播完与手动点击下一首，支持全部 4 种播放模式。 */
export function decideNextTrack(params: {
  playMode: PlayMode
  autoEnded: boolean
  currentPageIndex: number
  totalPages: number
  currentQueueIndex: number
  queueLength: number
  randomValue?: number
}): NextTrackDecision {
  const {
    playMode,
    autoEnded,
    currentPageIndex,
    totalPages,
    currentQueueIndex,
    queueLength,
    randomValue = Math.random(),
  } = params

  // 1. 单曲循环且自然播完：重播当前分P
  if (autoEnded && playMode === 'single_loop') {
    return { kind: 'replay' }
  }

  // 2. 多P合集内优先顺序播下一分P（随机模式除外，以便随机跳队列）
  if (playMode !== 'shuffle' && totalPages > 1 && currentPageIndex + 1 < totalPages) {
    return { kind: 'page', pageIndex: currentPageIndex + 1 }
  }

  if (queueLength <= 0) {
    return { kind: 'stop' }
  }

  // 3. 随机模式：队列大于 1 时避开当前项，防止连续抽中同一首
  if (playMode === 'shuffle') {
    if (queueLength === 1) {
      return { kind: 'queue', queueIndex: 0 }
    }
    const clamped = Math.max(0, Math.min(0.999999, randomValue))
    const rawIdx = Math.floor(clamped * (queueLength - 1))
    const nextIdx = rawIdx >= currentQueueIndex ? rawIdx + 1 : rawIdx
    return { kind: 'queue', queueIndex: nextIdx }
  }

  // 4. 顺序播放：播到队尾自然结束时停止，手动点击则允许回到开头
  if (playMode === 'sequence' && autoEnded && currentQueueIndex + 1 >= queueLength) {
    return { kind: 'stop' }
  }

  const safeCur = currentQueueIndex < 0 ? 0 : currentQueueIndex
  return { kind: 'queue', queueIndex: (safeCur + 1) % queueLength }
}

/** 计算上一首目标：优先回退多P内的上一分P，否则在队列中向前循环。 */
export function decidePrevTrack(params: {
  currentTime: number
  currentPageIndex: number
  currentQueueIndex: number
  queueLength: number
}): NextTrackDecision {
  const { currentTime, currentPageIndex, currentQueueIndex, queueLength } = params

  if (currentTime > 3) {
    return { kind: 'replay' }
  }
  if (currentPageIndex > 0) {
    return { kind: 'page', pageIndex: currentPageIndex - 1 }
  }
  if (queueLength <= 0) {
    return { kind: 'stop' }
  }
  const safeCur = currentQueueIndex < 0 ? 0 : currentQueueIndex
  return { kind: 'queue', queueIndex: (safeCur - 1 + queueLength) % queueLength }
}
