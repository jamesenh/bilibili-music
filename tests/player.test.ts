/** 使用真实Pinia仓库和可控的音频结束事件验证连续操作，不访问网络。 */
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { it } from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import { createPinia } from 'pinia'

/** 将应用别名指向源码，保留实际的桥接参数转换。 */
registerHooks({
  resolve(id, context, next) {
    return next(id.startsWith('@/') ? new URL('../src/' + id.slice(2) + '.ts', import.meta.url).href : id, context)
  },
})
const { usePlayerStore } = await import('../src/stores/player.ts')
const video = { bvid: 'BVtest', title: '合集', duration: 600,
  pages: [1, 2, 3].map(page => ({ cid: 100 + page, page, part: 'P' + page, duration: 200 })) }
let audio: AudioStub
let requested: number
let saved: any

/** 只模拟音频事件，切歌、队列和播放状态都由真实仓库维护。 */
class AudioStub extends EventTarget {
  paused = true
  src = ''
  /** 保存当前实例供测试触发自然结束。 */
  constructor() { super(); audio = this }
  /** 模拟暂停。 */
  pause() { this.paused = true }
  /** 模拟成功开播。 */
  async play() { this.paused = false }
  /** 模拟清除媒体来源。 */
  removeAttribute() { this.src = '' }
  /** 测试无需实际解码。 */
  load() {}
}
Object.assign(globalThis, { Audio: AudioStub, window: { __TAURI_INTERNALS__: {
  convertFileSrc: (path: string) => path,
  /** 返回离线详情并捕获真实传给命令的音质。 */
  async invoke(cmd: string, args: any) {
    if (cmd === 'load_preferences') return {
      volume: 42, muted: true, playMode: 'sequence', quality: 30216,
      lastBvid: video.bvid, lastCid: 102, lastPositionMs: 17000,
    }
    if (cmd === 'save_preferences') saved = args.preferences
    if (cmd === 'get_video_detail') return video
    if (cmd === 'resolve_and_cache_audio') {
      requested = args.qualityId
      return { localPath: 'fixture', qualityId: requested, fromCache: true }
    }
  },
} } })

it('顺序播放三首后进入下一队列项并在队尾停止', async () => {
  const s = usePlayerStore(createPinia())
  s.playMode = 'sequence'
  await s.playVideo(video)
  s.addToQueue({ ...video, bvid: 'BVnext', pages: [video.pages[0]] })
  for (const page of [2, 3, 1]) {
    audio.dispatchEvent(new Event('ended'))
    await tick()
    assert.equal(s.currentPage.page, page)
  }
  assert.equal(s.currentVideo.bvid, 'BVnext')
  audio.dispatchEvent(new Event('ended'))
  await tick()
  assert.equal(s.isPlaying, false)
  assert.equal(s.queue.length, 2)
})

it('待补详情的首P原位去重，清空后不能复活旧曲', async () => {
  const s = usePlayerStore(createPinia())
  const bare = { ...video, pages: [] }
  s.addToQueue(bare)
  s.togglePlay()
  await tick()
  s.addToQueue(bare)
  assert.deepEqual(s.queue.map(q => q.id), ['BVtest_101'])
  s.clearQueue()
  s.togglePlay()
  await tick()
  assert.equal(s.currentVideo, null)
  assert.equal(s.duration, 0)
  assert.equal(s.queue.length, 0)
  assert.equal(s.isPlaying, false)
  assert.equal(audio.src, '')
})

it('本地第二P和待补详情的首P互不覆盖', async () => {
  const s = usePlayerStore(createPinia())
  const bare = { ...video, pages: [] }
  const second = { ...video, pages: [video.pages[1]], cachedQuality: 30216 }
  s.addToQueue(bare)
  await s.playVideo(second)
  assert.deepEqual(s.queue.map(q => q.id), ['BVtest_102', 'BVtest_0'])
  s.addToQueue(video)
  s.addToQueue(bare)
  assert.deepEqual(s.queue.map(q => q.id), ['BVtest_102', 'BVtest_101'])
})

it('恢复偏好不自动播放，同一分P只续播一次，清空后保存空位置', async () => {
  const s = usePlayerStore(createPinia())
  await s.initPreferences()
  assert.equal(s.volume, 0.42)
  assert.equal(s.isMuted, true)
  assert.equal(s.playMode, 'sequence')
  assert.equal(s.currentVideo, null)
  await s.playVideo(video, 1)
  assert.equal(s.currentTime, 17)
  await s.playVideo(video, 1)
  assert.equal(s.currentTime, 0)
  s.seek(22)
  await s.flushPreferences()
  assert.equal(saved.lastCid, 102)
  assert.equal(saved.lastPositionMs, 22000)
  s.clearQueue()
  await s.flushPreferences()
  assert.equal(saved.lastCid, 0)
})

it('缓存页直接点播使用记录的实际档位，手选音质仍可覆盖', async () => {
  const s = usePlayerStore(createPinia())
  await s.playVideo({ ...video, cachedQuality: 30216 })
  assert.equal(requested, 30216)
  s.setQuality(30232)
  await tick()
  assert.equal(requested, 30232)
})

it('随机播放独立开关回到原循环模式，循环键包含顺序播放', () => {
  const s = usePlayerStore(createPinia())
  s.playMode = 'list_loop'
  s.toggleRepeat()
  assert.equal(s.playMode, 'single_loop')
  s.toggleShuffle()
  assert.equal(s.playMode, 'shuffle')
  s.toggleShuffle()
  assert.equal(s.playMode, 'single_loop')
  s.toggleRepeat()
  assert.equal(s.playMode, 'sequence')
  s.toggleRepeat()
  assert.equal(s.playMode, 'list_loop')
})

it('历史写入成功后通知首页刷新当前分P', async () => {
  const s = usePlayerStore(createPinia())
  assert.equal(s.lastHistoryUpdatedAt, 0)
  await s.playVideo(video, 1)
  await tick()
  assert.equal(s.currentPage.cid, 102)
  assert.equal(s.lastHistoryUpdatedAt, 1)
})
