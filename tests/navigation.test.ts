/** 访问历史独立于播放器和网络，只在内存中记录页面与查询。 */
import assert from 'node:assert/strict'
import { it } from 'node:test'
import { home, travel, visit } from '../src/utils/navigation.ts'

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
