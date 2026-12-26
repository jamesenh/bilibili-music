/** 访问历史独立于播放器和网络，只在内存中记录页面与查询。 */
import assert from 'node:assert/strict'
import { it } from 'node:test'
import { forgetPlaylist, home, retainVisibleFavs, travel, visit } from '../src/utils/navigation.ts'

it('同时隐藏多个收藏夹后从前后记录移除全部入口，保留搜索意图和相近编号', () => {
  const stack = home()
  const search = { nav: 'discover', query: '古典', intent: 'download' } as const
  for (const entry of [{ nav: 'fav-1', query: '' }, search, { nav: 'fav-2', query: '' },
    { nav: 'fav-1', query: '' }, { nav: 'fav-12', query: '' }, { nav: 'fav-2', query: '' },
    { nav: 'playlist-1', query: '' }]) visit(stack, entry)
  travel(stack, -1)
  travel(stack, -1)
  travel(stack, -1)
  assert.deepEqual(retainVisibleFavs(stack, [12]), search)
  assert.equal(travel(stack, -1)?.nav, 'discover')
  assert.deepEqual(travel(stack, 1), search)
  assert.equal(travel(stack, 1)?.nav, 'fav-12')
  assert.equal(travel(stack, 1)?.nav, 'playlist-1')
  assert.equal(retainVisibleFavs(stack, []).nav, 'playlist-1')
  assert.deepEqual(travel(stack, -1), search)
  assert.equal(travel(stack, -1)?.nav, 'discover')
  assert.equal(travel(stack, -1), undefined)
})

it('删除歌单会清除前后记录中的所有旧入口，回到上次搜索并保留其他歌单', () => {
  const stack = home()
  const search = { nav: 'discover', query: '纯音乐', intent: 'play' } as const
  for (const entry of [{ nav: 'playlist-1', query: '' }, search, { nav: 'playlist-1', query: '' },
    { nav: 'playlist-12', query: '' }, { nav: 'playlist-1', query: '' }]) visit(stack, entry)
  travel(stack, -1)
  travel(stack, -1)
  assert.deepEqual(forgetPlaylist(stack, 1), search)
  assert.equal(travel(stack, -1)?.nav, 'discover')
  assert.deepEqual(travel(stack, 1), search)
  assert.equal(travel(stack, 1)?.nav, 'playlist-12')
  assert.equal(travel(stack, 1), undefined)
})

it('前后退恢复合集操作意图，边界和重复访问不会生成新记录', () => {
  const stack = home()
  const entry = { nav: 'discover', query: '蓝调', intent: 'download' } as const
  assert.equal(travel(stack, -1), undefined)
  visit(stack, entry)
  visit(stack, entry)
  visit(stack, { nav: 'history', query: '' })
  assert.equal(stack.entries.length, 3)
  assert.deepEqual(travel(stack, -1), entry)
  assert.equal(travel(stack, 1)?.nav, 'history')
  assert.equal(travel(stack, 1), undefined)
  assert.equal(stack.index, 2)
})

it('后退后切换导航会替换前进分支，允许相同搜索词对应不同操作', () => {
  const stack = home()
  visit(stack, { nav: 'discover', query: '爵士', intent: 'play' })
  visit(stack, { nav: 'discover', query: '爵士', intent: 'download' })
  assert.equal(travel(stack, -1)?.intent, 'play')
  visit(stack, { nav: 'cache', query: '' })
  assert.equal(travel(stack, 1), undefined)
  assert.equal(stack.entries.length, 3)
  assert.equal(stack.entries.at(-1)?.nav, 'cache')
})
