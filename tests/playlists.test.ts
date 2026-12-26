/** 通过真实歌单组合逻辑和桥接层验证分 P、桌面命令及异步切页，不访问用户曲库。 */
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { it } from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import { reactive } from 'vue'
import type { CachedTrackItem, PlaylistSummary, Video } from '../src/types/music.ts'
import { playbackQuality, playlistTracks, withPlaylistQualities } from '../src/utils/playlists.ts'

registerHooks({
  /** 保留应用内的别名导入，让 Node 直接加载 TypeScript 源码。 */
  resolve(id, context, next) {
    return next(id.startsWith('@/') ? new URL('../src/' + id.slice(2) + '.ts', import.meta.url).href : id, context)
  },
})
const { usePlaylists } = await import('../src/composables/usePlaylists.ts')
const bridge = await import('../src/services/tauriBridge.ts')

/** 三首时长不同的分 P，含有不应随歌单保存的旧缓存档位。 */
const album: Video = {
  bvid: 'BVtest', aid: 1, title: '合集', ownerName: '乐手', ownerMid: 2, duration: 306, pic: '',
  cachedQuality: 30280,
  pages: [1, 2, 3].map(page => ({ cid: page + 10, page, part: '曲目' + page, duration: page + 100 })),
}
/** 用两份独立摘要模拟切换歌单。 */
const summaries: PlaylistSummary[] = [{ id: 1, name: '晨间', trackCount: 1 }, { id: 2, name: '午后', trackCount: 1 }]

/** 创建指定视频、分 P 与音质的缓存索引，路径只用来检查不会传给播放器。 */
function cached(cid: number, qualityId: number, bvid = album.bvid): CachedTrackItem {
  return {
    cid, qualityId, bvid, pageIndex: cid - 10, part: '', title: '', artist: '', cover: '', duration: 100,
    codec: '', bandwidth: 0, fileName: '', filePath: '本机测试路径', cachedAt: 1, sizeBytes: 1,
  }
}

/**
 * 以主窗口相同的响应式包装记录通知与导航，测试间隔离命令结果。
 * @param invoke 桌面命令替身，省略时使用浏览器预览。
 */
function setup(invoke?: (cmd: string, args: Record<string, unknown>) => Promise<unknown>) {
  Object.assign(globalThis, { window: invoke ? { __TAURI_INTERNALS__: { invoke } } : {} })
  const messages: string[] = []
  const created: number[] = []
  const deleted: number[] = []
  const state = reactive(usePlaylists(msg => messages.push(msg), id => created.push(id), id => deleted.push(id)))
  return { state, messages, created, deleted }
}

it('按原顺序拆分所选曲目，保留真实 P 号与时长，缓存匹配不跨视频或分 P', () => {
  assert.deepEqual(playlistTracks(album, new Set()), [])
  assert.deepEqual(playlistTracks({ ...album, pages: [] }), [])
  const selected = playlistTracks(album, new Set([13, 12]))
  assert.deepEqual(selected.map(v => [v.duration, v.pages]), [[102, [album.pages[1]]], [103, [album.pages[2]]]])
  assert.notEqual(selected[0].pages[0], album.pages[1])
  const tracks = playlistTracks(album)
  assert.deepEqual(playlistTracks({ ...album, pages: [...album.pages, album.pages[0]] }), tracks)
  const result = withPlaylistQualities(tracks, [
    cached(11, 30216), cached(12, 30216), cached(12, 30280), cached(12, 30232), cached(13, 30280, 'BVother'),
  ])
  assert.deepEqual(result, [{ ...tracks[0], playlistQualities: [30216] }, { ...tracks[1], playlistQualities: [30216, 30280, 30232] }, tracks[2]])
  assert.deepEqual(result.map(track => playbackQuality(track, 30280)), [30216, 30280, 30280])
  assert.deepEqual(result.map(track => playbackQuality(track, 30232)), [30216, 30232, 30232])
  assert.deepEqual(playlistTracks(result[1]), [tracks[1]])
  assert.ok(tracks.every(track => !('cachedQuality' in track)))
})

it('桌面歌单命令沿用 camelCase 参数，以 bvid 和 cid 定位移动及移除的单曲', async () => {
  const calls: [string, Record<string, unknown>][] = []
  setup(async (cmd, args) => { calls.push([cmd, args ?? {}]) })
  const tracks = playlistTracks(album, new Set([12]))
  const target = { playlistId: 7, bvid: album.bvid, cid: 12 }
  await bridge.apiListPlaylists()
  await bridge.apiGetPlaylistTracks(7)
  await bridge.apiCreatePlaylist('清晨', tracks)
  await bridge.apiRenamePlaylist(7, '晴天')
  await bridge.apiAddPlaylistTracks(7, tracks)
  await bridge.apiEditPlaylistTrack(7, album.bvid, 12, 'down')
  await bridge.apiEditPlaylistTrack(7, album.bvid, 12, 'remove')
  await bridge.apiDeletePlaylist(7)
  assert.deepEqual(calls, [
    ['list_playlists', {}], ['get_playlist_tracks', { playlistId: 7 }],
    ['create_playlist', { name: '清晨', tracks }], ['rename_playlist', { playlistId: 7, name: '晴天' }],
    ['add_playlist_tracks', { playlistId: 7, tracks }], ['move_playlist_track', { ...target, direction: 'down' }],
    ['remove_playlist_track', target], ['delete_playlist', { playlistId: 7 }],
  ])
})

it('来回进入同一歌单时丢弃旧成功与失败回执，离开页面后不恢复内容', async () => {
  const requests = Array.from({ length: 4 }, () => Promise.withResolvers<Video[]>())
  let index = 0
  const { state } = setup(async cmd => cmd === 'list_playlists' ? structuredClone(summaries) : requests[index++].promise)
  await state.refresh()
  const first = state.open(1)
  const other = state.open(2)
  const latest = state.open(1)
  requests[1].reject('过时的错误')
  await other
  assert.equal(state.loading, true)
  assert.equal(state.loadError, '')
  const tracks = playlistTracks(album, new Set([12]))
  requests[2].resolve(tracks)
  await latest
  requests[0].resolve([])
  await first
  assert.equal(state.current?.id, 1)
  assert.deepEqual(state.tracks, tracks)
  const leaving = state.open(2)
  assert.deepEqual(state.tracks, [])
  await state.open(null)
  requests[3].resolve(tracks)
  await leaving
  assert.equal(state.current, undefined)
  assert.equal(state.loading, false)
  assert.deepEqual(state.tracks, [])
})

it('曲目读取失败可以重试，切页后旧的移动失败不打扰新歌单', async () => {
  const pending = Promise.withResolvers<void>()
  const [first, second] = playlistTracks(album)
  let failed = false
  const { state, messages } = setup(async (cmd, args) => {
    if (cmd === 'list_playlists') return structuredClone(summaries)
    if (cmd === 'move_playlist_track') return pending.promise
    if (!failed) {
      failed = true
      throw new Error('暂时无法读取')
    }
    return args.playlistId === 1 ? [first, second] : [second]
  })
  await state.refresh()
  await state.open(1)
  assert.ok(state.loadError)
  await state.open(1)
  assert.equal(state.loadError, '')
  assert.deepEqual(state.tracks, [first, second])
  const editing = state.edit(second, 'up')
  assert.equal(state.busy, true)
  await state.open(2)
  pending.reject('旧歌单已被删除')
  await editing
  assert.equal(state.busy, false)
  assert.deepEqual(messages, [])
  assert.deepEqual(state.tracks, [second])
})

it('名称去空白并按字符校验，保存中不可重复提交，失败保留弹窗并允许重试', async () => {
  const pending = Promise.withResolvers<PlaylistSummary>()
  const name = '🎵'.repeat(60)
  const saved = { id: 3, name, trackCount: 0 }
  const writes: unknown[] = []
  const { state, created } = setup(async (cmd, args) => {
    if (cmd === 'list_playlists') return structuredClone(writes.length > 1 ? [saved, ...summaries] : summaries)
    writes.push([cmd, args])
    return writes.length === 1 ? pending.promise : saved
  })
  await state.refresh()
  state.show({ kind: 'create' })
  for (const invalid of ['  ', '  晨间 ', name + '曲', '歌\t单']) {
    await state.submit(invalid)
    assert.ok(state.dialogError)
    assert.equal(state.busy, false)
  }
  assert.equal(writes.length, 0)
  const first = state.submit('  ' + name)
  state.show(null)
  await state.submit(name)
  assert.equal(state.busy, true)
  assert.deepEqual(writes, [['create_playlist', { name, tracks: [] }]])
  pending.reject('写入失败')
  await first
  assert.equal(state.dialog?.kind, 'create')
  assert.equal(state.dialogError, '写入失败')
  assert.deepEqual(created, [])
  assert.deepEqual(state.lists, summaries)
  await state.submit(name)
  assert.equal(state.dialog, null)
  assert.deepEqual(created, [3])
  assert.deepEqual(state.lists[0], saved)
})

it('启动时的旧摘要不能覆盖刚建好的歌单，随曲目创建时保留来源页', async () => {
  const pending = Promise.withResolvers<PlaylistSummary[]>()
  const saved = { id: 3, name: '夜晚', trackCount: 3 }
  let reads = 0
  const { state, created } = setup(async cmd => {
    if (cmd === 'create_playlist') return saved
    return ++reads === 1 ? pending.promise : [saved, ...summaries]
  })
  const startup = state.refresh()
  state.show({ kind: 'add', tracks: playlistTracks(album) })
  await state.submit(saved.name)
  pending.resolve(structuredClone(summaries))
  await startup
  await tick()
  assert.deepEqual(state.lists, [saved, ...summaries])
  assert.deepEqual(created, [])
})

it('创建期间离开原页只更新侧栏，不会被迟到的回执带到新歌单', async () => {
  const pending = Promise.withResolvers<PlaylistSummary>()
  const saved = { id: 3, name: '稍后听', trackCount: 0 }
  const { state, created, messages } = setup(async cmd => {
    if (cmd === 'create_playlist') return pending.promise
    if (cmd === 'list_playlists') return [saved, ...summaries]
    return playlistTracks(album)
  })
  state.show({ kind: 'create' })
  const creating = state.submit(saved.name)
  await state.open(1)
  pending.resolve(saved)
  await creating
  await tick()
  assert.deepEqual(created, [])
  assert.deepEqual(messages, [])
  assert.equal(state.current?.id, 1)
  assert.equal(state.lists[0].name, saved.name)
  assert.equal(state.dialog, null)
})

it('浏览器预览支持去重、改名、调序和删除，桌面读取失败不会回退到预览数据', async () => {
  const { state, messages, deleted } = setup()
  const [first, second] = playlistTracks(album)
  state.show({ kind: 'add', tracks: [first] })
  await state.submit('预览')
  const id = state.lists[0].id
  await state.open(id)
  for (let i = 0; i < 2; i++) {
    state.show({ kind: 'add', tracks: [first, second] })
    await state.submit(state.current!)
    assert.equal(state.current?.trackCount, 2)
  }
  assert.match(messages.at(-1)!, /已在/)
  await state.edit(second, 'up')
  assert.deepEqual(state.tracks, [second, first])
  await state.edit(first, 'remove')
  assert.deepEqual(state.tracks, [second])
  state.show({ kind: 'rename', list: state.current! })
  await state.submit(' 新名称 ')
  assert.equal(state.current?.name, '新名称')
  const desktop = setup(async () => { throw new Error('曲库不可用') })
  await desktop.state.refresh()
  assert.equal(desktop.state.listError, true)
  assert.deepEqual(desktop.state.lists, [])
  Object.assign(globalThis, { window: {} })
  state.show({ kind: 'delete', list: state.current! })
  await state.submit('')
  assert.deepEqual(deleted, [id])
  assert.deepEqual(await bridge.apiListPlaylists(), [])
})
