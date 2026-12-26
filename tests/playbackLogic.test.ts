/**
 * 验证前端切歌决策与播放模式纯逻辑，使用 Node 原生 test runner，不新增任何测试依赖。
 */
import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { decideNextTrack, decidePrevTrack } from '../src/utils/playbackLogic.ts'

describe('decideNextTrack 播放模式与多P切歌决策', () => {
  it('单曲循环自然播完时重播当前分P，手动点击下一首则继续切歌', () => {
    assert.deepEqual(
      decideNextTrack({
        playMode: 'single_loop',
        autoEnded: true,
        currentPageIndex: 0,
        totalPages: 3,
        currentQueueIndex: 0,
        queueLength: 2,
      }),
      { kind: 'replay' }
    )

    assert.deepEqual(
      decideNextTrack({
        playMode: 'single_loop',
        autoEnded: false,
        currentPageIndex: 0,
        totalPages: 3,
        currentQueueIndex: 0,
        queueLength: 2,
      }),
      { kind: 'page', pageIndex: 1 }
    )
  })

  it('多P合集在非随机模式下优先播下一分P，播完末P后再切队列下一首', () => {
    assert.deepEqual(
      decideNextTrack({
        playMode: 'list_loop',
        autoEnded: true,
        currentPageIndex: 1,
        totalPages: 3,
        currentQueueIndex: 0,
        queueLength: 2,
      }),
      { kind: 'page', pageIndex: 2 }
    )

    assert.deepEqual(
      decideNextTrack({
        playMode: 'list_loop',
        autoEnded: true,
        currentPageIndex: 2,
        totalPages: 3,
        currentQueueIndex: 0,
        queueLength: 2,
      }),
      { kind: 'queue', queueIndex: 1 }
    )
  })

  it('顺序播放到队列末尾自然结束时停止，手动点击下一首回到开头', () => {
    assert.deepEqual(
      decideNextTrack({
        playMode: 'sequence',
        autoEnded: true,
        currentPageIndex: 0,
        totalPages: 1,
        currentQueueIndex: 2,
        queueLength: 3,
      }),
      { kind: 'stop' }
    )

    assert.deepEqual(
      decideNextTrack({
        playMode: 'sequence',
        autoEnded: false,
        currentPageIndex: 0,
        totalPages: 1,
        currentQueueIndex: 2,
        queueLength: 3,
      }),
      { kind: 'queue', queueIndex: 0 }
    )
  })

  it('随机模式在队列大于1时不会连续抽到当前项', () => {
    for (const r of [0, 0.25, 0.5, 0.75, 0.99]) {
      const decision = decideNextTrack({
        playMode: 'shuffle',
        autoEnded: true,
        currentPageIndex: 0,
        totalPages: 1,
        currentQueueIndex: 1,
        queueLength: 3,
        randomValue: r,
      })
      assert.equal(decision.kind, 'queue')
      if (decision.kind === 'queue') {
        assert.notEqual(decision.queueIndex, 1)
      }
    }
  })
})

describe('decidePrevTrack 上一首决策', () => {
  it('已播超过3秒先回到开头，否则依次退回上一分P或队列上一首', () => {
    assert.deepEqual(
      decidePrevTrack({
        currentTime: 5.2,
        currentPageIndex: 1,
        currentQueueIndex: 1,
        queueLength: 3,
      }),
      { kind: 'replay' }
    )

    assert.deepEqual(
      decidePrevTrack({
        currentTime: 1.5,
        currentPageIndex: 2,
        currentQueueIndex: 1,
        queueLength: 3,
      }),
      { kind: 'page', pageIndex: 1 }
    )

    assert.deepEqual(
      decidePrevTrack({
        currentTime: 0.5,
        currentPageIndex: 0,
        currentQueueIndex: 0,
        queueLength: 3,
      }),
      { kind: 'queue', queueIndex: 2 }
    )
  })
})
