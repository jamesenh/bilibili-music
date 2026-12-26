/** 将应用内键盘输入映射为播放操作，聚焦范围和事件拦截由窗口层处理。 */

/** 播放快捷键可发出的动作，搜索仍交由标题栏处理。 */
export type PlaybackShortcut = 'toggle' | 'previous' | 'next' | 'seekBackward' | 'seekForward'
  | 'volumeDown' | 'volumeUp' | 'mute' | 'shuffle' | 'repeat' | 'help'

/** 仅读取按键、组合键和输入法状态，测试时无需创建窗口或真实键盘事件。 */
type ShortcutEvent = Pick<KeyboardEvent, 'key' | 'keyCode' | 'ctrlKey' | 'metaKey' | 'shiftKey'
  | 'altKey' | 'isComposing' | 'repeat' | 'defaultPrevented'>

/**
 * 保留输入法、控件已经处理的按键及系统组合键。
 * @param event 窗口收到的按下事件，部分 WebView 在输入法首尾事件中只报告键码 229。
 */
function reserved(event: ShortcutEvent): boolean {
  return event.defaultPrevented || event.isComposing || event.keyCode === 229 || event.altKey
    || (event.ctrlKey && event.metaKey)
}

/** 仅单独按 Ctrl 或 ⌘ 加 K 时聚焦搜索，避免覆盖其他系统编辑组合键。 */
export function isSearchShortcut(event: ShortcutEvent): boolean {
  return !reserved(event) && (event.ctrlKey || event.metaKey) && !event.shiftKey && !event.repeat
    && event.key.toLowerCase() === 'k'
}

/**
 * 识别播放快捷键，未匹配或按键重复可能导致多次切换时返回空值。
 * @param event 窗口收到的按下事件，按实际字符匹配以适应不同键盘布局。
 */
export function playbackShortcut(event: ShortcutEvent): PlaybackShortcut | null {
  if (reserved(event)) return null
  if (event.ctrlKey || event.metaKey) {
    if (event.repeat || event.shiftKey) return null
    if (event.key === 'ArrowLeft') return 'previous'
    if (event.key === 'ArrowRight') return 'next'
    return null
  }

  // 问号在常用布局上需要 Shift，中文标点模式还可能返回全角字符。
  if (event.key === '?' || event.key === '？') return event.repeat ? null : 'help'
  if (event.shiftKey) return null

  // 仅位置和音量允许按住连续调节，避免长按空格反复播放和暂停。
  switch (event.key) {
    case 'ArrowLeft': return 'seekBackward'
    case 'ArrowRight': return 'seekForward'
    case 'ArrowDown': return 'volumeDown'
    case 'ArrowUp': return 'volumeUp'
  }
  if (event.repeat) return null
  switch (event.key.toLowerCase()) {
    case ' ':
    case 'k': return 'toggle'
    case 'm': return 'mute'
    case 's': return 'shuffle'
    case 'r': return 'repeat'
    default: return null
  }
}
