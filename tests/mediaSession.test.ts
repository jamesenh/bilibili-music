/** 用响应式播放状态和本地媒体会话替身验证系统面板，不访问外网或真实系统媒体键。 */
import assert from 'node:assert/strict'
import { it } from 'node:test'
import { nextTick, reactive } from 'vue'
import { connectMediaSession } from '../src/services/mediaSession.ts'
import type { Page } from '../src/types/music.ts'

/** 记录 WebView 接收的全部展示内容，便于检查没有附加封面链接。 */
class Metadata implements MediaMetadata {
  /** 默认没有专辑。 */
  album = ''
  /** 默认没有作者。 */
  artist = ''
  /** 默认没有封面。 */
  artwork: MediaImage[] = []
  /** 默认没有曲名。 */
  title = ''
  /** 原样保留媒体面板收到的参数。 */
  constructor(init?: MediaMetadataInit) { Object.assign(this, init) }
}

/** 保存系统操作及播放卡片，测试可以主动派发某个系统媒体动作。 */
class Session implements MediaSession {
  /** 未选择曲目时没有媒体信息。 */
  metadata: MediaMetadata | null = null
  /** 开播前不占用系统播放状态。 */
  playbackState: MediaSessionPlaybackState = 'none'
  /** 最近同步的进度和时长，单位为秒。 */
  position?: MediaPositionState
  /** 仅保留仍可响应的操作。 */
  handlers = new Map<MediaSessionAction, MediaSessionActionHandler>()
  /** 模拟系统媒体键的注册和注销。 */
  setActionHandler(action: MediaSessionAction, handler: MediaSessionActionHandler | null): void {
    if (handler) this.handlers.set(action, handler)
    else this.handlers.delete(action)
  }
  /** 模拟系统面板的进度校准与清理。 */
  setPositionState(state?: MediaPositionState): void { this.position = state }
  /** 模拟系统传来的秒数和操作名称。 */
  send(action: MediaSessionAction, details: Partial<MediaSessionActionDetails> = {}): void {
    this.handlers.get(action)!({ action, ...details })
  }
}

/** 模拟选中第二 P 后的播放器，保留与仓库一致的进度边界和独立播放、暂停语义。 */
function makePlayer() {
  return reactive({
    /** 当前分 P 的对象引用用于区分同名曲目。 */
    currentPage: { cid: 102, page: 2, part: '第二首', duration: 42 } as Page | null,
    /** 当前分 P 的展示名称。 */
    displayTitle: '第二首',
    /** 展示用作者名。 */
    displayArtist: '测试作者',
    /** 解析中不接收旧曲操作。 */
    isResolving: false,
    /** 默认处于播放中。 */
    isPlaying: true,
    /** 当前分 P 时长，单位为秒。 */
    duration: 42,
    /** 当前播放位置，单位为秒。 */
    currentTime: 12.5,
    /** 记录上、下一首的调用顺序。 */
    tracks: [] as string[],
    /** 只开播。 */
    play() { this.isPlaying = true },
    /** 只暂停。 */
    pause() { this.isPlaying = false },
    /** 记录上一个队列动作。 */
    prevTrack() { this.tracks.push('上一首') },
    /** 记录下一个队列动作。 */
    nextTrack() { this.tracks.push('下一首') },
    /** 模拟仓库的进度限制。 */
    seek(seconds: number) { this.currentTime = Math.min(this.duration, Math.max(0, seconds)) },
  })
}

it('系统面板按分 P 展示纯文本，暂停时同步小数进度，清空和卸载时释放会话', async () => {
  const player = makePlayer()
  const session = new Session()
  const stop = connectMediaSession(player, session, Metadata)
  assert.deepEqual(session.metadata, new Metadata({ title: '第二首', artist: '测试作者' }))
  assert.equal(session.playbackState, 'playing')
  assert.deepEqual(session.position, { duration: 42, position: 12.5, playbackRate: 1 })
  player.currentTime = 12.9
  await nextTick()
  assert.equal(session.position?.position, 12.5)
  session.send('pause')
  session.send('pause')
  await nextTick()
  assert.equal(session.playbackState, 'paused')
  assert.equal(session.position?.position, 12.9)
  player.currentTime = 12.1
  await nextTick()
  assert.equal(session.position?.position, 12.1)
  session.send('play')
  session.send('play')
  await nextTick()
  assert.equal(session.playbackState, 'playing')
  session.send('nexttrack')
  session.send('previoustrack')
  assert.deepEqual(player.tracks, ['下一首', '上一首'])

  player.currentPage = null
  await nextTick()
  assert.equal(session.handlers.size, 0)
  assert.equal(session.metadata, null)
  assert.equal(session.position, undefined)
  assert.equal(session.playbackState, 'none')
  player.currentPage = { cid: 103, page: 3, part: '第三首', duration: 32 }
  player.displayTitle = '第三首'
  player.duration = 32
  await nextTick()
  assert.equal(session.metadata?.title, '第三首')
  assert.equal(session.position?.duration, 32)
  const delayed = session.handlers.get('pause')!
  stop()
  delayed({ action: 'pause' })
  assert.equal(player.isPlaying, true)
  player.currentTime++
  await nextTick()
  assert.equal(session.handlers.size, 0)
  assert.equal(session.metadata, null)
  assert.equal(session.position, undefined)
  assert.equal(session.playbackState, 'none')
})

it('解析时撤下旧曲控制，同名分 P 切换前后的迟到动作均不改变新曲', async () => {
  const player = makePlayer()
  const session = new Session()
  const stop = connectMediaSession(player, session, Metadata)
  const delayed = session.handlers.get('seekto')!
  player.isResolving = true
  delayed({ action: 'seekto', seekTime: 40 })
  assert.equal(player.currentTime, 12.5)
  await nextTick()
  assert.equal(session.handlers.size, 0)
  assert.equal(session.metadata, null)
  player.currentPage = { ...player.currentPage!, page: 5, cid: 105 }
  player.isResolving = false
  await nextTick()
  delayed({ action: 'seekto', seekTime: 40 })
  assert.equal(player.currentTime, 12.5)
  session.send('seekto', { seekTime: 23 })
  assert.equal(player.currentTime, 23)
  player.currentPage = { ...player.currentPage, page: 6, cid: 106 }
  session.send('pause')
  assert.equal(player.isPlaying, true)
  stop()
})

it('系统快进、快退和定位使用秒数，忽略非法进度，在时长更新后重新校准', async () => {
  const player = makePlayer()
  const session = new Session()
  const stop = connectMediaSession(player, session, Metadata)
  session.send('seekforward')
  assert.equal(player.currentTime, 17.5)
  session.send('seekbackward', { seekOffset: 8 })
  assert.equal(player.currentTime, 9.5)
  session.send('seekto')
  session.send('seekto', { seekTime: NaN })
  session.send('seekforward', { seekOffset: -10 })
  session.send('seekbackward', { seekOffset: Infinity })
  assert.equal(player.currentTime, 9.5)
  session.send('seekto', { seekTime: 0 })
  assert.equal(player.currentTime, 0)
  session.send('seekforward', { seekOffset: 50 })
  assert.equal(player.currentTime, 42)
  player.duration = 0
  session.send('seekto', { seekTime: 10 })
  await nextTick()
  assert.equal(player.currentTime, 42)
  assert.equal(session.position, undefined)
  player.duration = 35
  await nextTick()
  assert.deepEqual(session.position, { duration: 35, position: 35, playbackRate: 1 })
  stop()
})

it('平台完全缺失媒体会话或只实现部分操作时，保留可用控制且能安全清理', () => {
  const player = makePlayer()
  connectMediaSession(player, null)()
  const session = new Session()
  session.setPositionState = () => { throw new Error('不支持进度') }
  session.setActionHandler = (action, handler) => {
    if (action === 'seekto') throw new Error('不支持跳转')
    Session.prototype.setActionHandler.call(session, action, handler)
  }
  const stop = connectMediaSession(player, session, Metadata)
  session.send('seekforward', { seekOffset: 3 })
  session.send('pause')
  assert.equal(player.currentTime, 15.5)
  assert.equal(player.isPlaying, false)
  stop()
  assert.equal(session.handlers.size, 0)
})
