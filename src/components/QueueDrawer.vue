<script setup lang="ts">
/** 展示本地与云存储队列中的封面、作者和单曲时长，只有 B 站分 P 可加入本机歌单。 */
import Artwork from './Artwork.vue'
import { X, Trash2, Music2, AudioLines, ListPlus } from 'lucide-vue-next'
import { usePlayerStore } from '@/stores/player'
import { formatDuration } from '@/utils/format'
import type { QueueItem, Video } from '@/types/music'

const emit = defineEmits<{
  /** 已有详情时按队列行正在展示的分 P 添加，否则先由主窗口补全详情。 */
  'add-to-playlist': [video: Video, cid?: number]
}>()

const player = usePlayerStore()

/** 合集连播不新增队列项，高亮行展示当前分P而非最初的入口。 */
function displayedPage(item: QueueItem, index: number) {
  return player.currentIndex === index && player.currentVideo?.bvid === item.video.bvid
    ? player.currentPage : item.video.pages[item.pageIndex]
}

/** 当前云端曲目优先显示解码时长，其余读取远端保存的单曲时长，旧对象缺失时显示来源。 */
function displayedDuration(item: QueueItem, index: number): string {
  const seconds = displayedPage(item, index)?.duration || item.video.duration || 0
  if (item.video.r2Id) {
    const actual = player.currentIndex === index && player.duration ? player.duration : seconds
    return actual ? formatDuration(actual) : '云存储'
  }
  return formatDuration(seconds)
}

/** 选择队列中的曲目并交给播放仓库开始播放。 */
function playItem(item: QueueItem, index: number) {
  const page = displayedPage(item, index)
  const position = item.video.pages.findIndex(p => p.cid === page?.cid)
  void player.playVideo(item.video, position >= 0 ? position : item.pageIndex)
}

/** 阻止行点击冒泡并从队列移除指定位置。 */
function removeItem(e: Event, index: number) {
  e.stopPropagation()
  player.queue.splice(index, 1)
  if (player.currentIndex === index) {
    if (player.queue.length > 0) {
      const nextIdx = index % player.queue.length
      const nextItem = player.queue[nextIdx]
      void player.playVideo(nextItem.video, nextItem.pageIndex)
    } else {
      player.clearQueue()
    }
  } else if (player.currentIndex > index) {
    player.currentIndex--
  }
}
</script>

<template>
  <aside
    v-if="player.isQueueOpen"
    class="queue-drawer bg-surface-subtle border-l border-surface-border flex flex-col" aria-label="播放队列"
  >
    <!-- 头部 -->
    <div class="h-14 px-4 border-b border-surface-border flex items-center justify-between">
      <div class="flex items-center gap-2">
        <span class="text-[1.16em] font-semibold text-white">播放队列</span>
        <span class="text-xs font-mono text-neutral-500">({{ player.queue.length }})</span>
      </div>
      <div class="flex items-center gap-1">
        <button
          v-if="player.queue.length > 0"
          title="清空队列"
          class="p-1.5 rounded-lg text-neutral-400 hover:text-red-400 hover:bg-surface-hover transition-colors"
          @click="player.clearQueue()"
        >
          <Trash2 class="w-3.5 h-3.5" />
        </button>
        <button
          title="收起队列"
          class="p-1.5 rounded-lg text-neutral-400 hover:text-white hover:bg-surface-hover transition-colors"
          @click="player.isQueueOpen = false"
        >
          <X class="w-4 h-4" />
        </button>
      </div>
    </div>

    <!-- 列表内容 -->
    <div class="flex-1 overflow-y-auto p-2 flex flex-col gap-1">
      <div v-if="player.queue.length === 0" class="h-full flex flex-col items-center justify-center text-neutral-500 gap-2">
        <Music2 class="w-8 h-8 stroke-[1.5]" />
        <span class="text-xs">播放队列为空</span>
      </div>

      <div
        v-for="(item, index) in player.queue"
        :key="item.id"
        class="queue-row group flex items-center justify-between px-3 py-2 rounded-xl transition-colors cursor-pointer"
        tabindex="0" @keydown.enter.self="playItem(item, index)"
        :class="player.currentIndex === index
          ? 'bg-surface-panel text-bili-hot font-medium border border-bili-hot/20'
          : 'text-neutral-300 hover:bg-surface-hover hover:text-white'"
        @click="playItem(item, index)"
      >
        <div class="flex items-center gap-2.5 min-w-0 pr-2">
          <div class="queue-cover">
            <Artwork name="tree" />
            <img v-if="item.video.pic" :key="item.video.pic" :src="item.video.pic" referrerpolicy="no-referrer" alt="" loading="lazy"
              @error="($event.target as HTMLImageElement).hidden = true" />
            <span v-if="player.currentIndex === index && player.isPlaying"><AudioLines /></span>
          </div>
          <div class="flex flex-col min-w-0">
            <span class="truncate font-semibold" :title="displayedPage(item,index)?.part || item.video.title">
              {{ displayedPage(item, index)?.part || item.video.title }}
            </span>
            <span class="text-[.86em] text-neutral-400 truncate">
              {{ item.video.ownerName }}
            </span>
          </div>
        </div>

        <div class="flex items-center gap-2 shrink-0">
          <span class="text-[.86em] tabular-nums text-neutral-400 group-hover:hidden group-focus-within:hidden">
            {{ displayedDuration(item, index) }}
          </span>
          <button
            v-if="!item.video.r2Id"
            class="hidden group-hover:block group-focus-within:block text-neutral-400 hover:text-white p-1"
            title="添加到歌单"
            @click.stop="emit('add-to-playlist', item.video, displayedPage(item, index)?.cid)"
          >
            <ListPlus class="w-4 h-4" />
          </button>
          <button
            class="hidden group-hover:block group-focus-within:block text-neutral-400 hover:text-white p-1"
            title="移除"
            @click="removeItem($event, index)"
          >
            <X class="w-3.5 h-3.5" />
          </button>
        </div>
      </div>
    </div>
  </aside>
</template>

<style scoped>
.queue-row { flex:none; min-height:clamp(56px,4.6vw,84px); }
.queue-cover { position:relative; flex:none; width:clamp(36px,3vw,58px); aspect-ratio:1; border-radius:7px; overflow:hidden; }
.queue-cover img,.queue-cover span { position:absolute; inset:0; object-fit:cover; width:100%; height:100%; }
.queue-cover span { display:grid; place-items:center; background:#110f2077; color:white; }
.queue-cover span svg { width:55%; }
</style>
