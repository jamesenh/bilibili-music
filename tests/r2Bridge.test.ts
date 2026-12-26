/** 验证云盘文件上传的桌面 IPC 契约，分片只取自内存文件，不读真实用户目录。 */
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { it } from 'node:test'

registerHooks({
  /** 让 Node 加载使用项目别名的桥接层及预览模块。 */
  resolve(id, context, next) {
    return next(id.startsWith('@/') ? new URL('../src/' + id.slice(2) + '.ts', import.meta.url).href : id, context)
  },
})
const bridge = await import('../src/services/tauriBridge.ts')

/** 分片上限单位为字节，尾片长度应以实际文件为准。 */
const CHUNK_BYTES = 1024 * 1024
/** 桌面命令替身在开始上传时分配的任务编号。 */
const UPLOAD_ID = 'transfer-1'

/** 注入 Tauri 原生调用的替身，保留真实 invoke 的参数转换流程。 */
function desktop(invoke: (command: string, args: unknown, options?: unknown) => Promise<unknown>): void {
  Object.assign(globalThis, { window: { __TAURI_INTERNALS__: { invoke } } })
}

it('上传以纯文件名和字节数开始，首片确认后才发送带偏移量的二进制尾片', async t => {
  const file = new File([new Uint8Array(CHUNK_BYTES).fill(5), new Uint8Array([7, 8])], '夜曲 #1.flac')
  const sliced = t.mock.method(file, 'slice')
  const first = Promise.withResolvers<void>()
  const accepted = Promise.withResolvers<boolean>()
  const commands: string[] = []
  const chunks: ArrayBuffer[] = []
  const options: unknown[] = []
  let begin: unknown
  let finish: unknown
  desktop(async (cmd, args, metadata) => {
    commands.push(cmd)
    if (cmd === 'begin_r2_upload') {
      begin = args
      return UPLOAD_ID
    }
    if (cmd === 'append_r2_upload') {
      chunks.push(args as ArrayBuffer)
      options.push(metadata)
      if (chunks.length === 1) {
        first.resolve()
        return accepted.promise
      }
      return true
    }
    finish = args
    return true
  })
  const result = bridge.apiUploadR2File(file)
  await first.promise
  assert.deepEqual(begin, { fileName: file.name, size: CHUNK_BYTES + 2 })
  assert.equal(sliced.mock.callCount(), 1)
  assert.deepEqual(commands, ['begin_r2_upload', 'append_r2_upload'])
  accepted.resolve(true)
  assert.equal(await result, true)
  assert.deepEqual(commands, ['begin_r2_upload', 'append_r2_upload', 'append_r2_upload', 'finish_r2_upload'])
  assert.equal(sliced.mock.callCount(), 2)
  assert.ok(chunks.every(chunk => chunk instanceof ArrayBuffer))
  assert.equal(chunks[0].byteLength, CHUNK_BYTES)
  assert.ok(new Uint8Array(chunks[0]).every(byte => byte === 5))
  assert.deepEqual([...new Uint8Array(chunks[1])], [7, 8])
  assert.deepEqual(options, [0, CHUNK_BYTES].map(offset => ({
    headers: { 'x-r2-upload': UPLOAD_ID, 'x-r2-offset': String(offset) },
  })))
  assert.deepEqual(finish, { id: UPLOAD_ID })
})

it('远端提前拒绝同名对象时停止读取剩余文件，但仍等待最终跳过结果', async t => {
  const file = new File([new Uint8Array(CHUNK_BYTES + 1)], '同名.mp3')
  const sliced = t.mock.method(file, 'slice')
  const commands: string[] = []
  desktop(async cmd => {
    commands.push(cmd)
    return cmd === 'begin_r2_upload' ? UPLOAD_ID : false
  })
  assert.equal(await bridge.apiUploadR2File(file), false)
  assert.equal(sliced.mock.callCount(), 1)
  assert.deepEqual(commands, ['begin_r2_upload', 'append_r2_upload', 'finish_r2_upload'])
})

it('开始失败不撤销其他任务，发送或结束失败时只撤销本次传输且保留原始安全提示', async () => {
  const stages = ['begin_r2_upload', 'append_r2_upload', 'finish_r2_upload']
  for (const [index, failed] of stages.entries()) {
    const commands: string[] = []
    const cancelled: unknown[] = []
    desktop(async (cmd, args) => {
      commands.push(cmd)
      if (cmd === failed) throw '上传失败'
      if (cmd === 'abort_r2_upload') {
        cancelled.push(args)
        throw new Error('撤销失败')
      }
      return cmd === 'begin_r2_upload' ? UPLOAD_ID : true
    })
    await assert.rejects(bridge.apiUploadR2File(new File(['a'], '音频.wav')), error => error === '上传失败')
    assert.deepEqual(commands, [...stages.slice(0, index + 1), ...(index ? ['abort_r2_upload'] : [])])
    assert.deepEqual(cancelled, index ? [{ id: UPLOAD_ID }] : [])
  }
})

it('选择后文件不可读时撤销传输，原生异常中的路径不会显示在界面', async t => {
  const file = new File(['a'], '音频.aac')
  t.mock.method(file, 'slice', () => { throw new Error('不可显示的文件路径') })
  const commands: string[] = []
  desktop(async cmd => {
    commands.push(cmd)
    return UPLOAD_ID
  })
  await assert.rejects(bridge.apiUploadR2File(file), { message: '无法读取所选音频，请重新选择后重试' })
  assert.deepEqual(commands, ['begin_r2_upload', 'abort_r2_upload'])
})

it('浏览器仅能查询空连接，读取文件之前即拒绝上传，禁止其他云盘命令', async t => {
  Object.assign(globalThis, { window: {} })
  const file = new File(['a'], '音频.mp3')
  const sliced = t.mock.method(file, 'slice')
  assert.equal(await bridge.apiR2Status(), null)
  const desktopOnly = /请在桌面客户端使用 R2 云盘/
  await assert.rejects(bridge.apiUploadR2File(file), desktopOnly)
  assert.equal(sliced.mock.callCount(), 0)
  await assert.rejects(bridge.apiUploadR2Cached('缓存.m4a'), desktopOnly)
  await assert.rejects(bridge.apiListR2Tracks(), desktopOnly)
  await assert.rejects(bridge.apiConnectR2({
    accountId: '', bucket: '', prefix: '', accessKeyId: '', secretAccessKey: '',
  }), desktopOnly)
  await assert.rejects(bridge.apiResolveR2Audio('id'), desktopOnly)
  await assert.rejects(bridge.apiDisconnectR2(), desktopOnly)
})
