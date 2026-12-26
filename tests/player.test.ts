/** 使用真实 Pinia 仓库验证缓存开播通知、云端歌曲信息和连续播放，不访问网络。 */
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { it } from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import { createPinia } from 'pinia'
import { withPlaylistQualities } from '../src/utils/playlists.ts'
import { r2Video } from '../src/utils/r2.ts'
import type { PlayHistoryItem, Video } from '../src/types/music.ts'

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
/** 最近一次已提交给历史命令的记录，用于核对实际分 P 序号与时长。 */
let recorded: PlayHistoryItem

/**
 * 从离线合集构造歌单中的单曲，每个分 P 使用不同的时长以便检查。
 * @param page 原合集内从 1 开始的分 P 序号。
 */
function playlistTrack(page: number): Video {
  const duration = 80 + page
  return {
    ...video, duration, aid: 42, pic: '', ownerName: '测试作者', ownerMid: 7,
    pages: [{ ...video.pages[page - 1], duration }],
  }
}

/** 模拟音频元数据与播放事件，切歌、队列和播放状态都由真实仓库维护。 */
class AudioStub extends EventTarget {
  paused = true
  src = ''
  /** 解码前时长未知，单位为秒。 */
  duration = Number.NaN
  /** 由播放仓库同步的播放位置，单位为秒。 */
  currentTime = 0
  /** 保存当前实例供测试触发自然结束。 */
  constructor() { super(); audio = this }
  /** 模拟暂停事件，使测试覆盖真实播放仓库的状态回写。 */
  pause() {
    this.paused = true
    this.dispatchEvent(new Event('pause'))
  }
  /** 模拟开播事件，支持系统媒体键重复请求同一状态。 */
  async play() {
    this.paused = false
    this.dispatchEvent(new Event('play'))
  }
  /** 模拟清除媒体来源。 */
  removeAttribute() { this.src = '' }
  /** 测试无需实际解码。 */
  load() {}
}
Object.assign(globalThis, { Audio: AudioStub, window: { __TAURI_INTERNALS__: {
  /** 让云盘协议可在断言中辨别，默认资源沿用本地路径。 */
  convertFileSrc: (path: string, protocol: string) => protocol === 'asset' ? path : protocol + '://' + path,
  /** 返回离线详情与云盘资源，捕获实际传给命令的音质和历史记录。 */
  async invoke(cmd: string, args: any) {
    if (cmd === 'load_preferences') return {
      volume: 42, muted: true, playMode: 'sequence', quality: 30216,
      lastBvid: video.bvid, lastCid: 102, lastPositionMs: 17000,
    }
    if (cmd === 'save_preferences') saved = args.preferences
    if (cmd === 'record_play_history') recorded = args.item
    if (cmd === 'get_video_detail') return video
    if (cmd === 'resolve_r2_audio') return { localPath: args.id, protocol: 'r2' }
    if (cmd === 'resolve_and_cache_audio') {
      requested = args.qualityId
      return { localPath: 'fixture', qualityId: requested, fromCache: true }
    }
  },
} } })

/** 使用与云盘页一致的单曲适配逻辑，两个同名文件必须能在队列中独立定位。 */
function cloudTrack(id: string): Video {
  return r2Video({ id, title: '同名曲目', key: id + '/同名曲目.m4a', sizeBytes: 1234 })
}

it('缓存命中和首次下载都在开播后发布纯文件名及分 P 曲名，重播同一文件仍发布新快照', async t => {
  const ipc = window.__TAURI_INTERNALS__
  const original = ipc.invoke
  t.mock.method(ipc, 'invoke', async (command: string, args: any) => {
    if (command !== 'resolve_and_cache_audio') return original(command, args)
    const hit = args.video.pages[args.pageIndex].cid === 102
    return {
      localPath: hit ? 'C:\\离线目录\\第二首.m4a' : '/tmp/缓存/第三首.m4a',
      qualityId: 30280, fromCache: hit,
    }
  })
  const s = usePlayerStore(createPinia())
  const starting = s.playVideo(video, 1)
  assert.equal(s.lastPlayedCache, null)
  await starting
  const first = s.lastPlayedCache
  assert.deepEqual(first, { fileName: '第二首.m4a', title: 'P2' })
  assert.equal(s.lastCacheUpdatedAt, 0)
  s.pause()
  s.play()
  await tick()
  assert.equal(s.lastPlayedCache, first)
  await s.playVideo(video, 1)
  assert.notEqual(s.lastPlayedCache, first)
  assert.deepEqual(s.lastPlayedCache, first)
  await s.playVideo(video, 2)
  assert.deepEqual(s.lastPlayedCache, { fileName: '第三首.m4a', title: 'P3' })
  assert.ok(s.lastCacheUpdatedAt > 0)
})

it('播放失败、取消或开声回执迟到时不发布自动上传通知，云端回放不回传文件', async () => {
  const s = usePlayerStore(createPinia())
  const play = audio.play
  audio.play = async () => { throw new Error('解码失败') }
  await s.playVideo(video, 0)
  assert.equal(s.lastPlayedCache, null)
  let finish!: () => void
  audio.play = () => new Promise<void>(resolve => { finish = resolve })
  const cancelled = s.playVideo(video, 1)
  await tick()
  assert.equal(s.lastPlayedCache, null)
  s.pause()
  finish()
  await cancelled
  assert.equal(s.lastPlayedCache, null)
  const delayed = s.playVideo(video, 2)
  await tick()
  audio.play = play
  await s.playVideo(cloudTrack('a'))
  finish()
  await delayed
  assert.equal(s.isPlaying, true)
  assert.equal(s.lastPlayedCache, null)
})

it('从另一台设备读取的歌曲快照可独立展示封面、作者和时长，解码后以实际时长为准', async () => {
  const s = usePlayerStore(createPinia())
  const foreign = r2Video({
    id: 'remote', key: 'archive/audio.m4a', sizeBytes: 1234,
    title: '远端曲名', artist: '测试作者', duration: 272, coverId: 'picture',
  }, 'cloudcover://picture')
  await s.playPlaylist([foreign, cloudTrack('next')])
  assert.equal(s.displayTitle, '远端曲名')
  assert.equal(s.displayArtist, '测试作者')
  assert.equal(s.displayCover, 'cloudcover://picture')
  assert.equal(s.duration, 272)
  audio.duration = 271.2
  audio.dispatchEvent(new Event('loadedmetadata'))
  assert.equal(s.duration, 271.2)
  s.nextTrack()
  await tick()
  assert.equal(s.queue[0].video.pic, 'cloudcover://picture')
  assert.equal(s.queue[0].video.pages[0].duration, 272)
  assert.equal(s.displayCover, '')
  assert.equal(s.lastPlayedCache, null)
})

it('R2 同名曲目按对象标识连播，实际时长可定位，不调用 B 站解析或历史命令', async t => {
  const calls = t.mock.method(window.__TAURI_INTERNALS__, 'invoke')
  const s = usePlayerStore(createPinia())
  s.playMode = 'sequence'
  await s.playPlaylist([cloudTrack('a'), cloudTrack('b')])
  assert.equal(audio.src, 'r2://a')
  assert.equal(s.duration, 0)
  audio.duration = 83.5
  audio.dispatchEvent(new Event('loadedmetadata'))
  s.seek(38)
  s.setQuality(30232)
  await tick()
  assert.equal(s.duration, 83.5)
  assert.equal(audio.currentTime, 38)
  assert.equal(s.actualQualityId, null)
  audio.dispatchEvent(new Event('ended'))
  await tick()
  assert.equal(audio.src, 'r2://b')
  assert.equal(s.currentIndex, 1)
  assert.equal(s.duration, 0)
  assert.equal(s.isPlaying, true)
  assert.equal(s.lastHistoryUpdatedAt, 0)
  assert.equal(s.lastCacheUpdatedAt, 0)
  assert.deepEqual(calls.mock.calls.map(call => call.arguments), [
    ['cancel_resolve_audio', {}, undefined], ['resolve_r2_audio', { id: 'a' }, undefined],
    ['cancel_resolve_audio', {}, undefined], ['resolve_r2_audio', { id: 'b' }, undefined],
  ])
})

it('R2 快照不完整时拒绝请求详情，保留正在播放的普通分 P 和队列', async t => {
  const s = usePlayerStore(createPinia())
  await s.playVideo(video, 2)
  const calls = t.mock.method(window.__TAURI_INTERNALS__, 'invoke')
  await s.playVideo({ ...cloudTrack('a'), pages: [] })
  await s.playPlaylist([cloudTrack('b'), { ...cloudTrack('a'), r2Id: undefined }])
  assert.equal(calls.mock.callCount(), 0)
  assert.equal(s.currentPage?.cid, 103)
  assert.equal(s.isPlaying, true)
  assert.deepEqual(s.queue.map(item => item.id), ['BVtest_103'])
})

it('R2 解码失败后可重新点播，断开云盘时移除失效来源并丢弃迟到点播结果', async t => {
  const s = usePlayerStore(createPinia())
  await s.playVideo(cloudTrack('a'))
  audio.dispatchEvent(new Event('error'))
  assert.equal(s.isPlaying, false)
  assert.equal(audio.src, '')
  assert.match(s.lastError, /R2/)
  s.togglePlay()
  await tick()
  assert.equal(s.lastError, '')
  assert.equal(audio.src, 'r2://a')
  assert.equal(s.isPlaying, true)
  s.addToQueue(playlistTrack(2))
  const ipc = window.__TAURI_INTERNALS__
  const original = ipc.invoke
  let finish!: () => void
  const pending = new Promise<void>(resolve => { finish = resolve })
  t.mock.method(ipc, 'invoke', async (command: string, args: unknown) => {
    if (command === 'resolve_r2_audio') await pending
    return original(command, args)
  })
  const starting = s.playVideo(cloudTrack('b'))
  await tick()
  assert.equal(s.isResolving, true)
  s.clearR2Tracks()
  finish()
  await starting
  assert.equal(s.isResolving, false)
  assert.equal(s.isPlaying, false)
  assert.equal(audio.src, '')
  assert.equal(s.currentVideo, null)
  assert.deepEqual(s.queue.map(item => item.id), ['BVtest_102'])
  s.play()
  await tick()
  assert.equal(s.currentPage?.cid, 102)
})

it('R2 首次开声前暂停会撤销旧地址，恢复时重新请求且忽略迟到的播放失败', async t => {
  const calls = t.mock.method(window.__TAURI_INTERNALS__, 'invoke')
  const s = usePlayerStore(createPinia())
  const start = audio.play
  let rejectFirst!: (error: Error) => void
  audio.play = () => new Promise<void>((_, reject) => { rejectFirst = reject })
  const first = s.playVideo(cloudTrack('a'))
  await tick()
  assert.equal(s.isResolving, true)
  assert.equal(audio.src, 'r2://a')
  s.pause()
  assert.equal(audio.src, '')
  audio.play = start
  s.play()
  await tick()
  rejectFirst(new Error('旧资源已取消'))
  await first
  assert.equal(calls.mock.calls.filter(call => call.arguments[0] === 'resolve_r2_audio').length, 2)
  assert.equal(s.lastError, '')
  assert.equal(audio.src, 'r2://a')
  assert.equal(s.isPlaying, true)
})

it('断开 R2 只移除云盘项，普通曲目的位置、分 P、播放状态与队列顺序不变', async () => {
  const s = usePlayerStore(createPinia())
  await s.playPlaylist([cloudTrack('a'), playlistTrack(3), cloudTrack('b'), playlistTrack(2)], 3)
  s.seek(43)
  s.clearR2Tracks()
  assert.equal(s.currentIndex, 1)
  assert.equal(s.currentPage?.cid, 102)
  assert.equal(audio.currentTime, 43)
  assert.equal(s.isPlaying, true)
  assert.deepEqual(s.queue.map(item => item.id), ['BVtest_103', 'BVtest_102'])
  await s.playVideo(cloudTrack('a'))
  const switching = s.playVideo({ ...video, pages: [] })
  s.clearR2Tracks()
  await switching
  assert.equal(s.currentPage?.cid, 101)
  assert.equal(s.isPlaying, true)
})

it('R2 仅在首次获取真实时长后按同一云盘对象续播，重播从头开始', async t => {
  const ipc = window.__TAURI_INTERNALS__
  const original = ipc.invoke
  t.mock.method(ipc, 'invoke', async (command: string, args: unknown) => {
    const result = await original(command, args)
    return command === 'load_preferences' ? { ...result, lastBvid: 'R2a', lastCid: 1 } : result
  })
  const s = usePlayerStore(createPinia())
  await s.initPreferences()
  const start = audio.play.bind(audio)
  audio.play = async () => {
    audio.duration = 190
    audio.dispatchEvent(new Event('loadedmetadata'))
    return start()
  }
  await s.playVideo(cloudTrack('a'))
  assert.equal(s.currentTime, 17)
  assert.equal(audio.currentTime, 17)
  await s.playVideo(cloudTrack('a'))
  assert.equal(audio.currentTime, 0)
  await s.flushPreferences()
  assert.equal(saved.lastBvid, 'R2a')
})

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

it('歌单从选中行替换队列，同一视频的不同分 P 按歌单顺序切换并独立续播', async () => {
  const s = usePlayerStore(createPinia())
  await s.initPreferences()
  s.addToQueue({ ...video, bvid: 'BVold' })
  const tracks = [playlistTrack(3), { ...playlistTrack(2), cachedQuality: 30232 }, playlistTrack(1)]
  await s.playPlaylist(tracks, 1)
  assert.deepEqual(s.queue.map(item => item.id), ['BVtest_103', 'BVtest_102', 'BVtest_101'])
  assert.equal(s.currentIndex, 1)
  assert.equal(s.currentPageIndex, 0)
  assert.equal(s.displayTitle, 'P2')
  assert.equal(s.duration, 82)
  assert.equal(s.currentTime, 17)
  assert.equal(requested, 30232)
  assert.deepEqual([recorded.cid, recorded.pageIndex, recorded.duration], [102, 2, 82])

  // 删除、重排及修改源数据都不影响已经开播的队列快照。
  tracks[0].pages[0].part = '修改曲名'
  tracks.reverse()
  tracks.splice(1)
  s.seek(0)
  s.prevTrack()
  await tick()
  assert.equal(s.currentPage?.cid, 103)
  assert.equal(s.displayTitle, 'P3')
  assert.equal(s.duration, 83)
  assert.equal(requested, 30216)
  for (const cid of [102, 101]) {
    audio.dispatchEvent(new Event('ended'))
    await tick()
    assert.equal(s.currentPage?.cid, cid)
    assert.equal(s.currentTime, 0)
  }
  audio.dispatchEvent(new Event('ended'))
  await tick()
  assert.equal(s.isPlaying, false)
  assert.equal(s.queue.length, 3)
})

it('歌单连播时切换音质，下一首会在同一分 P 的可用缓存中重选档位', async () => {
  const s = usePlayerStore(createPinia())
  await s.initPreferences()
  const tracks = [playlistTrack(1), playlistTrack(2)]
  const cache = tracks.flatMap(track => [30216, 30280].map(qualityId => ({
    bvid: track.bvid, cid: track.pages[0].cid, qualityId,
  })))
  await s.playPlaylist(withPlaylistQualities(tracks, cache))
  assert.equal(requested, 30216)
  s.setQuality(30280)
  await tick()
  assert.equal(requested, 30280)
  s.nextTrack()
  await tick()
  assert.equal(s.currentPage?.cid, 102)
  assert.equal(requested, 30280)
})

it('空歌单、越界行号和不完整或重复的曲目不会打断原播放', async () => {
  const s = usePlayerStore(createPinia())
  await s.playVideo(video, 1)
  const original = s.queue
  const first = playlistTrack(1)
  await s.playPlaylist([])
  await s.playPlaylist([first], -1)
  await s.playPlaylist([first], 1)
  await s.playPlaylist([first], 0.5)
  await s.playPlaylist([first, first])
  await s.playPlaylist([first, { ...first, pages: [] }])
  await s.playPlaylist([{ ...first, pages: video.pages }])
  await s.playPlaylist([{ ...first, pages: [{ ...first.pages[0], cid: 0 }] }])
  assert.equal(s.queue, original)
  assert.equal(s.currentPage?.cid, 102)
  assert.equal(audio.paused, false)
  assert.equal(s.lastHistoryUpdatedAt, 1)
})

it('播放歌单后立即切歌不会沿用旧合集的分 P，随后清空会取消未完成的点播', async () => {
  const s = usePlayerStore(createPinia())
  await s.playVideo(video)
  const tracks = [playlistTrack(2), playlistTrack(3)]
  const starting = s.playPlaylist(tracks)
  s.nextTrack()
  await starting
  await tick()
  assert.equal(s.currentIndex, 1)
  assert.equal(s.currentPage?.cid, 103)
  assert.equal(s.lastHistoryUpdatedAt, 2)
  audio.dispatchEvent(new Event('ended'))
  await tick()
  assert.equal(s.currentPage?.cid, 102)
  const restarting = s.playPlaylist(tracks, 1)
  s.clearQueue()
  await restarting
  assert.equal(s.queue.length, 0)
  assert.equal(s.currentVideo, null)
  assert.equal(audio.src, '')
  assert.equal(s.isPlaying, false)
})

it('系统播放和暂停指令幂等，未开播时下一首从队首而非第二项开始', async () => {
  const s = usePlayerStore(createPinia())
  s.addToQueue(playlistTrack(2))
  s.addToQueue(playlistTrack(3))
  s.nextTrack()
  await tick()
  assert.equal(s.currentPage?.cid, 102)
  s.pause()
  s.pause()
  assert.equal(audio.paused, true)
  assert.equal(s.isPlaying, false)
  s.play()
  s.play()
  await tick()
  assert.equal(s.isPlaying, true)
  assert.equal(audio.paused, false)
  assert.equal(s.lastHistoryUpdatedAt, 1)
  s.clearQueue()
  s.play()
  assert.equal(s.isPlaying, false)
})

it('恢复播放的迟到错误不会覆盖切歌后的状态', async () => {
  const s = usePlayerStore(createPinia())
  await s.playVideo(video)
  s.pause()
  let rejectResume!: (reason: Error) => void
  const start = audio.play
  audio.play = () => new Promise<void>((_, reject) => { rejectResume = reject })
  s.play()
  audio.play = start
  await s.playVideo(video, 1)
  rejectResume(new Error('旧音频已取消'))
  await tick()
  assert.equal(s.lastError, '')
  assert.equal(s.currentPage?.cid, 102)
  assert.equal(s.isPlaying, true)
})

it('音量按整数百分点调节，边界静音可恢复，上限处加音量也能取消静音', async () => {
  const s = usePlayerStore(createPinia())
  s.volume = 0.03
  await tick()
  s.adjustVolume(-5)
  assert.equal(s.volume, 0)
  s.toggleMute()
  assert.equal(s.volume, 0.03)
  assert.equal(s.isMuted, false)
  for (let i = 0; i < 20; i++) s.adjustVolume(5)
  await tick()
  assert.equal(s.volume, 1)
  s.toggleMute()
  assert.equal(s.isMuted, true)
  s.adjustVolume(5)
  assert.equal(s.volume, 1)
  assert.equal(s.isMuted, false)
  s.adjustVolume(-5)
  s.adjustVolume(-5)
  assert.equal(s.volume, 0.9)
})

it('本首播完优先于单曲循环，只生效一次，主动切换分 P 会取消计划', async () => {
  const s = usePlayerStore(createPinia())
  s.setSleepTimer('track')
  assert.equal(s.sleepTimer, null)
  s.playMode = 'single_loop'
  await s.playVideo(video, 1)
  s.setSleepTimer('track')
  audio.dispatchEvent(new Event('ended'))
  await tick()
  assert.equal(s.sleepTimer, null)
  assert.equal(s.currentPage?.cid, 102)
  assert.equal(s.isPlaying, false)
  s.play()
  s.setSleepTimer('track')
  s.nextTrack()
  await tick()
  assert.equal(s.sleepTimer, null)
  assert.equal(s.currentPage?.cid, 103)
  assert.equal(s.isPlaying, true)
})

it('按分钟定时可替换、取消、跨分 P，清空队列会撤销旧计划', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1000 })
  const s = usePlayerStore(createPinia())
  await s.playVideo(video)
  const minute = 60_000
  s.setSleepTimer(15)
  assert.equal(s.sleepTimer, 1000 + 15 * minute)
  s.setSleepTimer(30)
  t.mock.timers.tick(15 * minute)
  assert.equal(s.isPlaying, true)
  await s.playVideo(video, 1)
  t.mock.timers.tick(15 * minute)
  // 到期恰逢曲尾时，已经排入事件队列的 ended 也不能使下一首开声。
  audio.dispatchEvent(new Event('ended'))
  await tick()
  assert.equal(s.isPlaying, false)
  assert.equal(audio.paused, true)
  assert.equal(s.sleepTimer, null)
  assert.equal(s.currentPage?.cid, 102)
  s.play()
  s.setSleepTimer(15)
  s.setSleepTimer(null)
  t.mock.timers.tick(15 * minute)
  assert.equal(s.isPlaying, true)
  s.setSleepTimer(60)
  s.clearQueue()
  assert.equal(s.sleepTimer, null)
})

it('计时到期取消正在解析的点播，迟到结果不能继续播放', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] })
  const s = usePlayerStore(createPinia())
  s.setSleepTimer(15)
  const pending = s.playVideo(video)
  assert.equal(s.isResolving, true)
  t.mock.timers.tick(15 * 60_000)
  await pending
  assert.equal(s.isPlaying, false)
  assert.equal(s.isResolving, false)
  assert.equal(audio.src, '')
  assert.equal(s.lastHistoryUpdatedAt, 0)
})
