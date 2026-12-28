/** 用内存中的桌面命令替身验证云存储的导航、曲目信息及手动与自动上传，不接触真实云盘。 */
import assert from 'node:assert/strict'
import { randomUUID } from 'node:crypto'
import { registerHooks } from 'node:module'
import { it } from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import type { R2Config, R2Status, R2Track } from '../src/types/music.ts'
import { r2FileError, r2Video } from '../src/utils/r2.ts'
import { createPlaylistQueue } from '../src/utils/playbackLogic.ts'

registerHooks({
  /** 沿用工程内路径别名，以真实的桥接模块构建命令参数。 */
  resolve(id, context, next) {
    return next(id.startsWith('@/') ? new URL('../src/' + id.slice(2) + '.ts', import.meta.url).href : id, context)
  },
})
const { useR2Drive } = await import('../src/composables/useR2Drive.ts')
const { apiCloudCoverUrl } = await import('../src/services/tauriBridge.ts')

/** 不包含凭据的测试连接摘要。 */
const status: R2Status = { accountId: 'a'.repeat(32), bucket: 'example', prefix: '歌曲/' }
/** 不同目录里两首同名歌曲，模拟完整列表。 */
const tracks: R2Track[] = ['晴天', '雨天'].map((album, i) => ({
  id: 'id' + i, key: '歌曲/' + album + '/散步.mp3', title: '散步', sizeBytes: i + 1,
}))
/** 同一合集的多首缓存项，桌面上传只依赖各自的文件名。 */
const cache = [1, 2, 3].map(page => ({ fileName: page + '.m4a', title: '专辑', part: '单曲' + page }))

/** 只在测试运行时生成临时标识，避免把凭据样本写入代码或失败输出。 */
function config(): R2Config {
  return { ...status, accessKeyId: randomUUID(), secretAccessKey: randomUUID() }
}

/** 按测试注入独立的命令替身，不提供时使用浏览器预览模式。 */
function setup(invoke?: (cmd: string, args: Record<string, unknown>) => Promise<unknown>) {
  Object.assign(globalThis, { window: invoke ? { __TAURI_INTERNALS__: { invoke } } : {} })
  let clears = 0
  return { drive: useR2Drive(() => { clears++ }), clears: () => clears }
}

it('同名云盘对象可顺序播放，队列只含对象标识和曲名，时长等待媒体元数据', () => {
  const queue = createPlaylistQueue(tracks.map(track => r2Video(track)))
  assert.deepEqual(queue.map(item => item.video.r2Id), ['id0', 'id1'])
  assert.notEqual(queue[0].id, queue[1].id)
  assert.equal(queue[0].video.bvid, 'R2id0')
  assert.deepEqual(queue[0].video.pages, [{ cid: 1, page: 1, part: '散步', duration: 0 }])
  assert.equal(JSON.stringify(queue).includes('歌曲/'), false)
  assert.equal(queue[1].video.pic, '')
  assert.equal(queue[1].video.ownerName, '未知作者')
})

it('云存储作者、单曲时长和同一对象的授权封面进入播放快照，拒绝远端图片网址', () => {
  const coverId = 'b'.repeat(64)
  const chosen = { ...tracks[0], artist: '乐手', duration: 126, coverId }
  Object.assign(globalThis, { window: { __TAURI_INTERNALS__: {
    /** 仅验证本地资源协议和标识，不实际读取图片。 */
    convertFileSrc: (id: string, protocol: string) => protocol + '://localhost/' + id,
  } } })
  const video = r2Video(chosen, apiCloudCoverUrl(chosen.coverId))
  assert.equal(video.pic, 'cloudcover://localhost/' + coverId)
  assert.equal(video.ownerName, '乐手')
  assert.equal(video.duration, 126)
  assert.equal(video.pages[0].duration, 126)
  assert.equal(apiCloudCoverUrl('https://example.invalid/image.jpg'), '')
  assert.equal(r2Video({ ...chosen, duration: -1 }).pages[0].duration, 0)
  setup()
  assert.equal(apiCloudCoverUrl(coverId), '')
})

it('音频大小边界、大小写后缀与无效文件在整个批次开始前检查', async () => {
  const limit = 512 * 1024 * 1024
  for (const ext of ['.Mp3', '.m4a', '.aac', '.flac', '.ogg', '.opus', '.wav']) {
    assert.equal(r2FileError({ name: '音乐' + ext, size: limit }), '')
  }
  assert.ok(r2FileError({ name: '音乐.mp3', size: limit + 1 }))
  assert.ok(r2FileError({ name: '音乐.mp3', size: 0 }))
  const commands: string[] = []
  const { drive } = setup(async cmd => {
    commands.push(cmd)
    return cmd === 'r2_status' ? status : []
  })
  await drive.open(true)
  await drive.upload([new File(['a'], '音乐.mp3'), new File(['b'], '歌词.mp3.txt')])
  assert.deepEqual(commands, ['r2_status', 'list_r2_tracks'])
  assert.match(drive.message, /不支持/)
  assert.equal(drive.canUpload, true)
})

it('浏览器预览禁止连接、读取和上传，云盘列表保持为空', async () => {
  const { drive, clears } = setup()
  await drive.open(true)
  await drive.change(config())
  await drive.upload(cache)
  assert.equal(clears(), 0)
  assert.equal(drive.status, null)
  assert.equal(drive.canUpload, false)
  assert.equal(drive.error, '')
  assert.deepEqual(drive.tracks, [])
})

it('连接只将凭据提交给连接命令，失败后不替换状态，断开时清理云盘队列和列表', async () => {
  let connected = false
  let attempt = 0
  const commands: string[] = []
  const { drive, clears } = setup(async (cmd, args) => {
    commands.push(cmd)
    if (cmd === 'connect_r2') {
      assert.deepEqual(Object.keys(args.config as R2Config).sort(), ['accessKeyId', 'accountId', 'bucket', 'prefix', 'secretAccessKey'])
      if (!attempt++) throw new Error('底层错误不可直接显示')
      connected = true
      return status
    }
    if (cmd === 'disconnect_r2') connected = false
    if (cmd === 'r2_status') return connected ? status : null
    return tracks
  })
  await drive.open(true)
  await drive.change(config())
  assert.equal(drive.status, null)
  assert.equal(drive.error, '更改云盘连接失败，请重试')
  assert.equal(clears(), 0)
  await drive.change(config())
  assert.deepEqual(drive.status, status)
  assert.deepEqual(drive.tracks, tracks)
  assert.equal(drive.error, '')
  assert.equal(clears(), 1)
  await drive.change(null)
  assert.equal(clears(), 2)
  assert.equal(drive.status, null)
  assert.deepEqual(drive.tracks, [])
  assert.deepEqual(commands, ['r2_status', 'connect_r2', 'connect_r2', 'r2_status', 'list_r2_tracks', 'disconnect_r2', 'r2_status'])
})

it('离开云盘后丢弃迟到的列表结果和错误，重新进入时只显示最新请求', async () => {
  const first = Promise.withResolvers<R2Track[]>()
  const second = Promise.withResolvers<R2Track[]>()
  const requests = [first.promise, second.promise, Promise.resolve(tracks)]
  const { drive } = setup(async cmd => cmd === 'r2_status' ? status : requests.shift())
  const old = drive.open(true)
  await tick()
  await drive.open(false)
  const other = drive.open(true)
  await tick()
  await drive.open(true)
  first.resolve([])
  second.reject('过时的错误')
  await Promise.all([old, other])
  assert.equal(drive.error, '')
  assert.equal(drive.loading, false)
  assert.deepEqual(drive.tracks, tracks)
  await drive.open(false)
  assert.deepEqual(drive.tracks, [])
})

it('上传按文件名串行执行，失败暂停，重试从失败项开始，同名跳过不计入新增', async () => {
  const pending = Promise.withResolvers<boolean>()
  const sent: unknown[] = []
  let reads = 0
  const { drive } = setup(async (cmd, args) => {
    if (cmd === 'r2_status') return status
    if (cmd === 'list_r2_tracks') return tracks.slice(0, reads++)
    sent.push(args)
    if (sent.length === 1) return pending.promise
    if (sent.length === 2) throw '权限不足'
    return sent.length !== 3
  })
  await drive.open(true)
  const uploading = drive.upload(cache)
  await drive.upload(cache)
  await drive.change(null)
  assert.deepEqual(sent, [{ fileName: '1.m4a' }])
  assert.equal(drive.uploading, true)
  pending.resolve(true)
  await uploading
  assert.equal(drive.paused, true)
  assert.equal(drive.canUpload, false)
  assert.equal(drive.uploaded, 1)
  assert.match(drive.message, /第 2 首上传失败/)
  assert.deepEqual(drive.tracks, tracks.slice(0, 1))
  await drive.resume()
  assert.equal(drive.uploaded, 2)
  assert.equal(drive.skipped, 1)
  assert.equal(drive.paused, false)
  assert.equal(drive.canUpload, true)
  assert.deepEqual(drive.tracks, tracks)
  assert.deepEqual(sent, ['1.m4a', '2.m4a', '2.m4a', '3.m4a'].map(fileName => ({ fileName })))
})

it('切页保留上传任务，取消后续仍等待当前文件确认，后台完成不刷新已离开的页面', async () => {
  const pending = Promise.withResolvers<boolean>()
  const commands: string[] = []
  const { drive } = setup(async cmd => {
    commands.push(cmd)
    if (cmd === 'r2_status') return status
    if (cmd === 'list_r2_tracks') return tracks
    return pending.promise
  })
  await drive.open(true)
  const uploading = drive.upload(cache)
  await drive.open(false)
  assert.equal(drive.uploading, true)
  drive.stop()
  assert.equal(drive.stopping, true)
  pending.resolve(true)
  await uploading
  assert.deepEqual(commands, ['r2_status', 'list_r2_tracks', 'upload_r2_cached'])
  assert.deepEqual(drive.tracks, [])
  assert.equal(drive.uploaded, 1)
  assert.equal(drive.uploading, false)
  assert.match(drive.message, /已取消/)
})

it('自动缓存默认关闭，仅在确认开启后接收新开播曲目，切页和重播不重复提交', async () => {
  const calls: unknown[] = []
  let enabled = false
  const confirm = Promise.withResolvers<void>()
  const { drive } = setup(async (cmd, args) => {
    if (cmd === 'r2_status') return { ...status, autoCache: enabled, connectionId: 'first' }
    if (cmd === 'list_r2_tracks') return []
    calls.push([cmd, args])
    if (cmd === 'set_cloud_auto_cache') {
      await confirm.promise
      enabled = true
    }
    return true
  })
  await drive.open(true)
  await drive.enqueuePlayed(cache[0])
  const setting = drive.setAutoCache(true)
  await drive.enqueuePlayed(cache[0])
  assert.equal(drive.status?.autoCache, false)
  confirm.resolve()
  await setting
  assert.equal(drive.status?.autoCache, true)
  await drive.open(false)
  await drive.enqueuePlayed(cache[1])
  await drive.open(true)
  await drive.enqueuePlayed(cache[1])
  assert.deepEqual(calls, [
    ['set_cloud_auto_cache', { connectionId: 'first', enabled: true }],
    ['upload_r2_cached', { fileName: '2.m4a', autoConnectionId: 'first' }],
  ])
})

it('恢复连接时沿用已开启的设置，自动缓存失败暂停，手动重试后继续后续分 P', async () => {
  const sent: unknown[] = []
  const { drive } = setup(async (cmd, args) => {
    if (cmd === 'r2_status') return { ...status, autoCache: true, connectionId: 'restored' }
    if (cmd === 'list_r2_tracks') return []
    sent.push(args)
    if (sent.length === 1) throw '网络错误'
    return sent.length === 2
  })
  const restoring = drive.restore()
  // 启动后立即点开本地缓存，云存储页从未挂载，仍应恢复当前连接。
  await drive.open(false)
  await restoring
  await drive.enqueuePlayed(cache[0])
  await drive.enqueuePlayed(cache[1])
  await drive.enqueuePlayed(cache[0])
  assert.equal(drive.paused, true)
  assert.equal(drive.total, 2)
  assert.equal(sent.length, 1)
  await drive.open(true)
  assert.match(drive.message, /网络错误/)
  await drive.resume()
  assert.deepEqual(sent, ['1.m4a', '1.m4a', '2.m4a'].map(fileName => ({ fileName, autoConnectionId: 'restored' })))
  assert.equal(drive.uploaded, 1)
  assert.equal(drive.skipped, 1)
  assert.equal(drive.paused, false)
})

it('手动批次中收到自动缓存事件时按文件名去重，等待全部手动任务完成后再上传', async () => {
  const pending = Promise.withResolvers<boolean>()
  const sent: unknown[] = []
  const { drive } = setup(async (cmd, args) => {
    if (cmd === 'r2_status') return { ...status, autoCache: true, connectionId: 'serial' }
    if (cmd === 'list_r2_tracks') return []
    sent.push(args)
    return sent.length === 1 ? pending.promise : true
  })
  await drive.open(true)
  const running = drive.upload(cache.slice(0, 2))
  for (const item of cache) await drive.enqueuePlayed(item)
  assert.deepEqual(sent, [{ fileName: '1.m4a' }])
  pending.resolve(true)
  await running
  assert.deepEqual(sent, [
    { fileName: '1.m4a' }, { fileName: '2.m4a' }, { fileName: '3.m4a', autoConnectionId: 'serial' },
  ])
  assert.equal(drive.uploaded, 3)
})

it('关闭开关只取消排队中的自动任务，保留已开始的请求和用户明确选择的缓存', async () => {
  const pending = Promise.withResolvers<boolean>()
  const sent: unknown[] = []
  let enabled = true
  const { drive } = setup(async (cmd, args) => {
    if (cmd === 'r2_status') return { ...status, autoCache: enabled, connectionId: 'auto' }
    if (cmd === 'set_cloud_auto_cache') return enabled = false
    if (cmd === 'list_r2_tracks') return []
    sent.push(args)
    return sent.length === 1 ? pending.promise : true
  })
  await drive.open(true)
  const running = drive.enqueuePlayed(cache[0])
  await drive.enqueuePlayed(cache[1])
  await drive.enqueuePlayed(cache[2])
  await drive.upload([cache[2]])
  await drive.setAutoCache(false)
  assert.equal(drive.status?.autoCache, false)
  assert.equal(sent.length, 1)
  pending.resolve(true)
  await running
  assert.deepEqual(sent, [{ fileName: '1.m4a', autoConnectionId: 'auto' }, { fileName: '3.m4a' }])
  assert.equal(drive.uploaded, 2)
  assert.equal(drive.total, 2)
})

it('断开时清理后续自动缓存，旧连接的失败回执不暂停新连接或重传旧文件', async () => {
  const pending = Promise.withResolvers<boolean>()
  let active: R2Status | null = { ...status, autoCache: true, connectionId: 'old' }
  const sent: unknown[] = []
  const { drive } = setup(async (cmd, args) => {
    if (cmd === 'r2_status') return active
    if (cmd === 'disconnect_r2') return active = null
    if (cmd === 'connect_r2') return active = { ...status, autoCache: true, connectionId: 'next' }
    if (cmd === 'list_r2_tracks') return []
    sent.push(args)
    return sent.length === 1 ? pending.promise : true
  })
  await drive.open(true)
  const running = drive.enqueuePlayed(cache[0])
  await drive.enqueuePlayed(cache[1])
  await drive.change(null)
  assert.equal(drive.status, null)
  await drive.change(config())
  await drive.enqueuePlayed(cache[2])
  pending.reject('旧连接已失效')
  await running
  await drive.open(false)
  await drive.open(true)
  assert.equal(drive.paused, false)
  assert.equal(drive.uploaded, 1)
  assert.deepEqual(sent, [
    { fileName: '1.m4a', autoConnectionId: 'old' }, { fileName: '3.m4a', autoConnectionId: 'next' },
  ])
})

it('迟到的状态查询不能覆盖刚保存的开关，保存失败仍保留上次确认的设置', async () => {
  const pending = Promise.withResolvers<R2Status>()
  let reads = 0
  const current = { ...status, connectionId: 'current', autoCache: false }
  const { drive } = setup(async (cmd, args) => {
    if (cmd === 'r2_status') return reads++ === 0 ? current : pending.promise
    if (cmd === 'set_cloud_auto_cache' && !args.enabled) throw '无法保存'
    return []
  })
  await drive.open(true)
  const reading = drive.open(true)
  await drive.setAutoCache(true)
  pending.resolve(current)
  await reading
  assert.equal(drive.status?.autoCache, true)
  await drive.setAutoCache(false)
  assert.equal(drive.error, '无法保存')
  assert.equal(drive.status?.autoCache, true)
})

it('重启无法恢复时允许忘记云盘，系统拒绝删除时保留重试入口', async () => {
  let saved = true
  let denied = true
  const { drive, clears } = setup(async cmd => {
    if (cmd === 'r2_status' && saved) throw 'R2 鉴权失败'
    if (cmd === 'disconnect_r2') {
      if (denied) throw '无法清除连接'
      saved = false
    }
    return null
  })
  await drive.restore()
  await drive.open(true)
  assert.equal(drive.status, null)
  assert.equal(drive.restoreFailed, true)
  assert.equal(drive.canDisconnect, true)
  await drive.change(null)
  assert.equal(drive.error, '无法清除连接')
  assert.equal(drive.canDisconnect, true)
  assert.equal(clears(), 0)
  denied = false
  await drive.change(null)
  assert.equal(drive.restoreFailed, false)
  assert.equal(drive.canDisconnect, false)
  assert.equal(drive.error, '')
  assert.equal(clears(), 1)
})

it('启动恢复期间进入再离开云盘共用一次查询，离开后仍恢复自动缓存授权', async () => {
  const pending = Promise.withResolvers<R2Status>()
  const calls: string[] = []
  const { drive } = setup(async cmd => {
    calls.push(cmd)
    if (cmd === 'r2_status') return pending.promise
    return true
  })
  const startup = drive.restore()
  const opening = drive.open(true)
  await drive.open(false)
  pending.resolve({ ...status, connectionId: 'renewed', autoCache: true })
  await Promise.all([startup, opening])
  assert.deepEqual(drive.tracks, [])
  await drive.enqueuePlayed(cache[0])
  assert.deepEqual(calls, ['r2_status', 'upload_r2_cached'])
})
