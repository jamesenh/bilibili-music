/** 在内存中模拟桌面命令，验证本机收藏夹显示设置、请求隔离和保存时机。 */
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { it } from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import { reactive } from 'vue'
import type { FavFolder } from '../src/types/music.ts'
import { findVisibleFav } from '../src/utils/favFolders.ts'

registerHooks({
  /** 使用与应用相同的别名加载真实组合函数和桥接层。 */
  resolve(id, context, next) {
    return next(id.startsWith('@/') ? new URL('../src/' + id.slice(2) + '.ts', import.meta.url).href : id, context)
  },
})
const { useFavFolders } = await import('../src/composables/useFavFolders.ts')

/** 同名收藏夹只能用编号区分，私密标记不影响当前账号的访问入口。 */
const folders: FavFolder[] = [
  { id: 1, title: '喜欢', mediaCount: 4, isPrivate: false },
  { id: 12, title: '喜欢', mediaCount: 0, isPrivate: true },
]

/** 注入隔离的 IPC 回执，缺省时模拟无桌面权限的浏览器预览。 */
function setup(invoke?: (cmd: string, args: Record<string, unknown>) => Promise<unknown>) {
  Object.assign(globalThis, { window: invoke ? { __TAURI_INTERNALS__: { invoke } } : {} })
  return reactive(useFavFolders())
}

it('本人私密收藏夹可按编号打开，切换公开状态不丢失入口，隐藏、换号和登出后旧入口失效', async () => {
  let list = folders
  const state = setup(async (cmd, args) => {
    if (cmd === 'load_hidden_fav_folders') return args.mid === 8 ? [] : [12]
    if (cmd === 'get_user_fav_folders') return list
    assert.equal(cmd, 'save_hidden_fav_folders')
  })
  await state.setAccount(8)
  assert.deepEqual(findVisibleFav(state.visible, 'fav-1'), folders[0])
  assert.deepEqual(findVisibleFav(state.visible, 'fav-12'), folders[1])
  assert.equal(findVisibleFav(state.visible, 'fav-12abc'), undefined)
  list = [{ ...folders[0], isPrivate: true }, folders[1]]
  await state.refresh()
  assert.deepEqual(findVisibleFav(state.visible, 'fav-1'), list[0])
  state.edit()
  await state.save(new Set([12]))
  assert.equal(findVisibleFav(state.visible, 'fav-1'), undefined)
  assert.deepEqual(findVisibleFav(state.visible, 'fav-12'), folders[1])
  await state.setAccount(9)
  assert.equal(findVisibleFav(state.visible, 'fav-12'), undefined)
  assert.deepEqual(findVisibleFav(state.visible, 'fav-1'), list[0])
  await state.setAccount()
  assert.equal(findVisibleFav(state.visible, 'fav-1'), undefined)
})

it('按编号编辑同名收藏夹，保留暂缺项，刷新后维持选择且新收藏夹默认显示', async () => {
  const calls: unknown[] = []
  let list = folders
  const state = setup(async (cmd, args) => {
    calls.push([cmd, args ?? {}])
    if (cmd === 'load_hidden_fav_folders') return [99, 1]
    if (cmd === 'get_user_fav_folders') return list
    assert.equal(cmd, 'save_hidden_fav_folders')
  })
  await state.setAccount(8)
  assert.deepEqual(state.visible, [folders[1]])
  state.edit()
  state.cancel()
  await state.save(new Set())
  assert.deepEqual(state.visible, [folders[1]])
  state.edit()
  await state.save(new Set([1]))
  assert.deepEqual(state.visible, [folders[0]])
  list = [{ ...folders[1], id: 99 }, folders[1], { ...folders[0], id: 3 }, { ...folders[0], title: '新名字' }]
  await state.refresh()
  assert.deepEqual(state.visible, list.slice(2))
  assert.deepEqual(calls, [
    ['load_hidden_fav_folders', { mid: 8 }],
    ['get_user_fav_folders', {}],
    ['save_hidden_fav_folders', { mid: 8, hiddenIds: [99, 12] }],
    ['get_user_fav_folders', {}],
  ])
})

it('保存失败不改变侧栏，阻止重复提交，允许重试、全部隐藏及重新显示', async () => {
  const pending = Promise.withResolvers<void>()
  const writes: unknown[] = []
  const state = setup(async (cmd, args) => {
    if (cmd === 'load_hidden_fav_folders') return []
    if (cmd === 'get_user_fav_folders') return folders
    writes.push(args)
    if (writes.length === 1) return pending.promise
  })
  await state.setAccount(9)
  state.edit()
  const saving = state.save(new Set())
  state.cancel()
  await state.save(new Set([12]))
  assert.equal(state.saving, true)
  assert.equal(state.editing, true)
  assert.deepEqual(state.visible, folders)
  pending.reject(new Error('模拟写入失败'))
  await saving
  assert.equal(state.saving, false)
  assert.ok(state.saveError)
  assert.equal(state.editing, true)
  assert.deepEqual(state.visible, folders)
  await state.save(new Set())
  assert.equal(state.editing, false)
  assert.deepEqual(state.visible, [])
  assert.deepEqual(state.folders, folders)
  state.edit()
  assert.equal(state.saveError, '')
  await state.save(new Set([1, 12]))
  assert.deepEqual(state.visible, folders)
  assert.deepEqual(writes, [
    { mid: 9, hiddenIds: [1, 12] }, { mid: 9, hiddenIds: [1, 12] }, { mid: 9, hiddenIds: [] },
  ])
})

it('换号和退出后迟到的配置、列表及保存结果均不会影响新账号的编辑器', async () => {
  const config = Promise.withResolvers<number[]>()
  const list = Promise.withResolvers<FavFolder[]>()
  const write = Promise.withResolvers<void>()
  let reads = 0
  const state = setup(async (cmd, args) => {
    if (cmd === 'load_hidden_fav_folders') return args.mid === 1 ? config.promise : [args.mid]
    if (cmd === 'get_user_fav_folders') return ++reads === 1 ? list.promise : folders
    assert.equal(cmd, 'save_hidden_fav_folders')
    return write.promise
  })
  const first = state.setAccount(1)
  const second = state.setAccount(2)
  await tick()
  assert.equal(state.loading, true)
  await state.setAccount(3)
  config.resolve([])
  list.resolve([])
  await Promise.all([first, second])
  assert.equal(reads, 2)
  assert.deepEqual(state.visible, folders)
  state.edit()
  const saving = state.save(new Set())
  await state.setAccount()
  assert.equal(state.editing, false)
  assert.deepEqual(state.folders, [])
  await state.setAccount(12)
  state.edit()
  write.resolve()
  await saving
  assert.deepEqual(state.visible, [folders[0]])
  assert.equal(state.editing, true)
  assert.equal(state.saving, false)
  assert.equal(state.saveError, '')
})

it('读取失败不展示未经筛选的内容，重试后可编辑，刷新失败仍保留已筛选的列表', async () => {
  let configs = 0
  let lists = 0
  const state = setup(async cmd => {
    if (cmd === 'load_hidden_fav_folders') {
      if (++configs === 1) throw new Error('配置损坏')
      return [1]
    }
    if (++lists > 1) throw new Error('获取失败')
    return folders
  })
  await state.setAccount(8)
  assert.ok(state.loadError)
  assert.deepEqual(state.visible, [])
  state.edit()
  assert.equal(state.editing, false)
  await state.refresh()
  assert.equal(state.loadError, '')
  assert.deepEqual(state.visible, [folders[1]])
  await state.refresh()
  assert.ok(state.loadError)
  assert.deepEqual(state.visible, [folders[1]])
  state.edit()
  assert.equal(state.editing, true)
})

it('浏览器预览不会以模拟列表替代真实账号的收藏夹设置', async () => {
  const state = setup()
  await state.setAccount(8)
  await state.refresh()
  state.edit()
  assert.equal(state.editing, false)
  assert.deepEqual(state.folders, [])
  assert.equal(state.loadError, '')
})
