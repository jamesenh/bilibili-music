/** 使用独立按键样本检查播放快捷键、搜索、按住重复及输入法边界。 */
import assert from 'node:assert/strict'
import { it } from 'node:test'
import { isSearchShortcut, playbackShortcut } from '../src/utils/playbackShortcuts.ts'

/** 提供一次普通按下事件，按用例指定组合键、输入法或长按状态。 */
function pressed(key: string, options: Partial<KeyboardEvent> = {}) {
  return {
    key, keyCode: 0, ctrlKey: false, metaKey: false, shiftKey: false, altKey: false,
    isComposing: false, repeat: false, defaultPrevented: false, ...options,
  }
}

it('空格或 K 切换播放，静音、随机、循环和问号各自只响应一次', () => {
  for (const [key, action] of [
    [' ', 'toggle'], ['k', 'toggle'], ['K', 'toggle'], ['m', 'mute'], ['S', 'shuffle'],
    ['r', 'repeat'], ['?', 'help'], ['？', 'help'],
  ]) {
    assert.equal(playbackShortcut(pressed(key)), action)
    assert.equal(playbackShortcut(pressed(key, { repeat: true })), null)
  }
  assert.equal(playbackShortcut(pressed('?', { shiftKey: true })), 'help')
  assert.equal(playbackShortcut(pressed('/')), null)
})

it('方向键可连续调节进度与音量，按住 Ctrl 或 ⌘ 加左右键只切一首', () => {
  for (const [key, action] of [
    ['ArrowLeft', 'seekBackward'], ['ArrowRight', 'seekForward'],
    ['ArrowDown', 'volumeDown'], ['ArrowUp', 'volumeUp'],
  ]) {
    assert.equal(playbackShortcut(pressed(key)), action)
    assert.equal(playbackShortcut(pressed(key, { repeat: true })), action)
  }
  for (const modifier of [{ ctrlKey: true }, { metaKey: true }]) {
    assert.equal(playbackShortcut(pressed('ArrowLeft', modifier)), 'previous')
    assert.equal(playbackShortcut(pressed('ArrowRight', modifier)), 'next')
    assert.equal(playbackShortcut(pressed('ArrowLeft', { ...modifier, repeat: true })), null)
    assert.equal(playbackShortcut(pressed('ArrowDown', modifier)), null)
  }
})

it('Ctrl 或 ⌘ 加 K 只聚焦搜索，普通 K 只控制播放', () => {
  for (const modifier of [{ ctrlKey: true }, { metaKey: true }]) {
    const event = pressed('k', modifier)
    assert.equal(isSearchShortcut(event), true)
    assert.equal(playbackShortcut(event), null)
    assert.equal(isSearchShortcut(pressed('K', { ...modifier, repeat: true })), false)
  }
  assert.equal(isSearchShortcut(pressed('k')), false)
  assert.equal(playbackShortcut(pressed('k')), 'toggle')
})

it('保留输入法选词、已处理事件和未约定的组合键', () => {
  for (const options of [
    { isComposing: true }, { keyCode: 229 }, { defaultPrevented: true }, { altKey: true },
    { shiftKey: true }, { ctrlKey: true, metaKey: true },
  ]) {
    assert.equal(playbackShortcut(pressed('k', options)), null)
    assert.equal(playbackShortcut(pressed('ArrowLeft', options)), null)
    assert.equal(playbackShortcut(pressed('ArrowRight', { ...options, ctrlKey: true })), null)
    assert.equal(isSearchShortcut(pressed('k', { ...options, ctrlKey: true })), false)
  }
  assert.equal(playbackShortcut(pressed('s', { ctrlKey: true })), null)
  assert.equal(playbackShortcut(pressed('?', { metaKey: true })), null)
})
