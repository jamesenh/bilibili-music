/** 将当前分 P 的播放状态同步到系统媒体面板，所有控制仍由播放器仓库执行。 */
import { watch } from 'vue'
import type { usePlayerStore } from '@/stores/player'

/** 仅接收系统播放控制需要的响应式状态和操作，不读取缓存路径或封面地址。 */
type SessionPlayer = Pick<ReturnType<typeof usePlayerStore>,
  'currentPage' | 'displayTitle' | 'displayArtist' | 'isResolving' | 'isPlaying' |
  'duration' | 'currentTime' | 'play' | 'pause' | 'nextTrack' | 'prevTrack' | 'seek'>

/** WebView 可能只实现部分媒体操作，逐项尝试，避免单个不支持的动作阻断其余控制和本地播放。 */
function trySessionUpdate(update: () => void): void {
  try {
    update()
  } catch {
    // 平台能力不足时保留窗口与托盘控制，不把系统异常传给用户或写入日志。
  }
}

/**
 * 在桌面主窗口接管系统媒体键和播放信息，切歌解析期间撤销上一首的控制。
 * @param player 主窗口共享的 Pinia 播放器。
 * @param session WebView 提供的媒体会话，缺失时不安装监听。
 * @param Metadata WebView 的媒体信息构造函数，测试时可传入本地替身。
 * @returns 卸载时调用的清理函数，同时使已排队的系统回调失效。
 */
export function connectMediaSession(
  player: SessionPlayer,
  session: MediaSession | null = globalThis.navigator?.mediaSession,
  Metadata: typeof MediaMetadata = globalThis.MediaMetadata,
): () => void {
  if (!session) return () => {}

  return watch(
    [() => player.isResolving ? null : player.currentPage, () => player.displayTitle, () => player.displayArtist],
    ([page, title, artist], _, onCleanup) => {
      if (!page) return
      let active = true
      // 只发布曲名和作者，避免系统面板为了封面另行发起网络请求。
      trySessionUpdate(() => { session.metadata = new Metadata({ title, artist }) })

      /** 系统可能传入无效位置，只有实际时长已知时才让仓库将秒数限制在曲目范围内。 */
      function seek(seconds?: number): void {
        if (seconds !== undefined && Number.isFinite(seconds) && Number.isFinite(player.duration) && player.duration > 0) {
          player.seek(seconds)
        }
      }

      /** 系统给出的步长以秒为单位，未指定时与窗口快进、快退保持一致。 */
      function skip(direction: -1 | 1, offset = 5): void {
        if (Number.isFinite(offset) && offset > 0) seek(player.currentTime + direction * offset)
      }

      const actions: [MediaSessionAction, MediaSessionActionHandler][] = [
        ['play', () => player.play()],
        ['pause', () => player.pause()],
        ['previoustrack', () => player.prevTrack()],
        ['nexttrack', () => player.nextTrack()],
        ['seekto', ({ seekTime }) => seek(seekTime)],
        ['seekbackward', ({ seekOffset }) => skip(-1, seekOffset)],
        ['seekforward', ({ seekOffset }) => skip(1, seekOffset)],
      ]
      for (const [action, handle] of actions) {
        trySessionUpdate(() => session.setActionHandler(action, details => {
          // Vue 批量刷新前也可能收到系统回调，必须再次确认当前分 P。
          if (active && !player.isResolving && player.currentPage === page) handle(details)
        }))
      }

      const stopPlayback = watch(() => player.isPlaying, playing => {
        trySessionUpdate(() => { session.playbackState = playing ? 'playing' : 'paused' })
      }, { immediate: true })
      // 播放中系统会自行推进时间，每秒校准一次即可；暂停和手动拖动时保留小数精度。
      const stopPosition = watch([
        () => player.isPlaying, () => player.duration,
        () => player.isPlaying ? Math.floor(player.currentTime) : player.currentTime,
      ], () => {
        const { duration, currentTime } = player
        if (!Number.isFinite(duration) || duration <= 0 || !Number.isFinite(currentTime)) {
          trySessionUpdate(() => session.setPositionState?.())
          return
        }
        // WebView 会拒绝超出时长的进度，解码器更新实际时长时两者可能短暂错位。
        const position = Math.min(duration, Math.max(0, currentTime))
        trySessionUpdate(() => session.setPositionState?.({ duration, position, playbackRate: 1 }))
      }, { immediate: true })

      onCleanup(() => {
        active = false
        stopPlayback()
        stopPosition()
        for (const [action] of actions) trySessionUpdate(() => session.setActionHandler(action, null))
        trySessionUpdate(() => session.setPositionState?.())
        trySessionUpdate(() => { session.playbackState = 'none' })
        trySessionUpdate(() => { session.metadata = null })
      })
    },
    { immediate: true },
  )
}
