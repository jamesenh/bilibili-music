/** 统一接收主窗口快捷键和原生播放控制，窗口卸载后停止监听并丢弃旧回调。 */
import { onMounted, onUnmounted, ref, watch, type Ref } from 'vue'
import { connectMediaSession } from '@/services/mediaSession'
import { apiExitApp, apiListenPlayback, apiSyncPlaybackTray, isTauri } from '@/services/tauriBridge'
import type { usePlayerStore } from '@/stores/player'
import type { TrayAction, TrayPlatform, TrayPlayback } from '@/types/music'
import { playbackShortcut, type PlaybackShortcut } from '@/utils/playbackShortcuts'

/** 表单与弹窗保留键盘操作，聚焦按钮上的空格仍触发按钮本身，避免一次按键执行两次。 */
function reservesKeyboard(event: KeyboardEvent): boolean {
  if (document.querySelector('[role="dialog"], dialog[open]')) return true
  const target = event.target
  if (!(target instanceof Element)) return false
  if (target.closest('input, textarea, select, [role="textbox"], [role="slider"]') ||
    (target instanceof HTMLElement && target.isContentEditable)) return true
  return event.key === ' ' && !!target.closest('button, [role="button"], a[href], summary')
}

/**
 * 将用户操作转交 Pinia 和标题栏，浏览器预览只安装应用内按键。
 * @param player 主窗口唯一的播放仓库。
 * @param openHelp 显示键盘帮助，保持标题栏的对话框焦点管理。
 */
export function usePlaybackControls(player: ReturnType<typeof usePlayerStore>, openHelp: () => void): {
  /** 只在后端确认图标实际存在时提示关闭留存。 */
  trayPlatform: Ref<TrayPlatform>
  /** 标题栏与原生菜单共用的保存并退出入口。 */
  exit: () => Promise<void>
} {
  const trayPlatform = ref<TrayPlatform>(null)
  let mounted = false
  let exiting = false
  let stopMedia: (() => void) | undefined
  let unlisten: (() => void) | undefined
  let stopSync: (() => void) | undefined

  /** 合并短时间内重复的退出请求，先落盘最后位置，失败时仍可再次尝试退出。 */
  async function exit(): Promise<void> {
    if (exiting || !isTauri()) return
    exiting = true
    try {
      await player.flushPreferences()
      await apiExitApp()
    } catch {
      exiting = false
      player.lastError = '退出失败，请重试'
    }
  }

  /** 托盘和快捷键复用同一组动作，解析完成前不允许定位到旧音源。 */
  function dispatch(action: PlaybackShortcut | TrayAction): void {
    if (!mounted || exiting) return
    switch (action) {
      case 'toggle': return player.togglePlay()
      case 'previous': return player.prevTrack()
      case 'next': return player.nextTrack()
      case 'seekBackward':
      case 'seekForward':
        if (player.currentPage && !player.isResolving && player.duration > 0) {
          player.seek(player.currentTime + (action === 'seekForward' ? 5 : -5))
        }
        return
      case 'volumeDown': return player.adjustVolume(-5)
      case 'volumeUp': return player.adjustVolume(5)
      case 'mute': return player.toggleMute()
      case 'shuffle': return player.toggleShuffle()
      case 'repeat': return player.toggleRepeat()
      case 'help': return openHelp()
      case 'quit': return void exit()
    }
  }

  /** 只拦截已识别且未被控件占用的按键，保留输入法和系统快捷键。 */
  function onKeydown(event: KeyboardEvent): void {
    const action = playbackShortcut(event)
    if (!action || reservesKeyboard(event)) return
    event.preventDefault()
    dispatch(action)
  }

  /** 仅监听系统菜单所需字段，音频时间推进不产生额外 IPC。 */
  function snapshot(): TrayPlayback {
    return {
      title: player.currentPage ? player.displayTitle : '',
      artist: player.currentVideo?.ownerName ?? '',
      playing: player.isPlaying,
      resolving: player.isResolving,
      hasTracks: !!player.currentPage || player.queue.length > 0,
      muted: player.isMuted || !player.volume,
      volume: Math.round(player.volume * 100),
    }
  }

  // 拖动音量和快速切歌时只排队最新快照，防止旧命令迟到覆盖新菜单。
  let pending: TrayPlayback | undefined
  let syncing = false
  /** 保持单个在途命令，桌面入口不可用时不影响本地音频播放。 */
  async function syncTray(state: TrayPlayback): Promise<void> {
    pending = state
    if (syncing) return
    syncing = true
    try {
      while (mounted && pending) {
        const next = pending
        pending = undefined
        const platform = await apiSyncPlaybackTray(next).catch(() => null)
        if (mounted) trayPlatform.value = platform
      }
    } finally {
      syncing = false
    }
  }

  onMounted(async () => {
    mounted = true
    window.addEventListener('keydown', onKeydown)
    if (!isTauri()) return
    stopMedia = connectMediaSession(player)
    try {
      const stop = await apiListenPlayback(dispatch)
      if (!mounted) return stop()
      unlisten = stop
      stopSync = watch(snapshot, syncTray, { immediate: true })
    } catch {
      if (mounted) player.lastError = '系统播放菜单连接失败，可继续使用窗口内的播放控件'
    }
  })

  onUnmounted(() => {
    mounted = false
    window.removeEventListener('keydown', onKeydown)
    unlisten?.()
    stopSync?.()
    stopMedia?.()
  })
  return { trayPlatform, exit }
}
