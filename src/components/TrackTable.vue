<script setup lang="ts">
/** 共用曲目行按分 P 高亮，本地歌单按行点播和排序，其他来源保留选集及缓存操作。 */
import { ref, watch } from 'vue'
import { Play, Plus, ListPlus, Download, ListMusic, Ellipsis, Trash2, AudioLines, Check, ArrowUp, ArrowDown, ListMinus } from 'lucide-vue-next'
import type { PlaylistDirection, Video } from '@/types/music'
import { formatDuration } from '@/utils/format'
import { usePlayerStore } from '@/stores/player'
import Artwork from './Artwork.vue'

const props = defineProps<{
  videos: Video[]
  compact?: boolean
  showDelete?: boolean
  downloadIntent?: boolean
  /** 本机歌单每一行都是独立曲目，点播时保留整张歌单的顺序。 */
  playlist?: boolean
  /** 曲库正在修改顺序或移除歌曲，暂不允许继续提交。 */
  editing?: boolean
}>()
const emit = defineEmits<{
  play: [video: Video, pageIndex?: number]
  'open-pages': [video: Video]
  'cache-all': [video: Video]
  'delete-item': [index: number]
  /** 打开歌单选择器，未取得详情时由上层补全分 P。 */
  'add-to-playlist': [video: Video]
  /** 从歌单中指定的零起始行号开始播放。 */
  'play-from': [index: number]
  /** 调整歌单位置或移除关联，不删除缓存。 */
  'edit-track': [video: Video, action: PlaylistDirection | 'remove']
}>()
const player = usePlayerStore()
const menu = ref(-1)
const added = ref(-1)
watch(() => props.videos, () => { menu.value = -1; added.value = -1 })

/** 普通行的首个分 P 下标固定为零，歌单使用整张列表内的行号。 */
function playRow(video: Video, index: number): void {
  if (props.playlist) emit('play-from', index)
  else emit('play', video, 0)
}

/** 只有列表行与当前分P一致时才显示播放指示。 */
function active(video: Video) {
  return player.currentVideo?.bvid === video.bvid &&
    (video.pages.length !== 1 || player.currentPage?.cid === video.pages[0].cid)
}

/** 首页和历史里的单分P优先显示曲名，搜索及收藏夹保留合集名。 */
function title(video: Video) {
  return video.pages.length === 1 && video.pages[0].part ? video.pages[0].part : video.title
}

/** 通过中央仓库去重入队，短暂显示操作反馈。 */
function enqueue(video: Video, i: number) {
  player.addToQueue(video)
  added.value = i
  window.setTimeout(() => { if (added.value === i) added.value = -1 }, 1200)
}
</script>

<template>
  <div class="tracks" :class="{ compact }" @keydown.esc="menu = -1">
    <div v-for="(video, i) in videos" :key="[video.bvid, video.pages[0]?.cid, video.cachedQuality, i].join('-')"
      class="track grid" :class="{ active: active(video) }" @dblclick="playRow(video, i)">
      <button class="cover" :title="'播放 ' + title(video)" @click="playRow(video, i)" @dblclick.stop>
        <Artwork name="tree" />
        <img v-if="video.pic" :key="video.pic" loading="lazy" :src="video.pic" alt="" referrerpolicy="no-referrer" @error="($event.target as HTMLImageElement).hidden = true" />
        <span v-if="active(video) && player.isPlaying" class="now"><AudioLines /></span>
        <span class="cover-play"><Play fill="currentColor" /></span>
      </button>
      <div class="meta">
        <strong class="truncate" :title="video.title">{{ title(video) }}</strong>
        <span class="truncate">{{ video.ownerName }}<template v-if="video.pages.length === 1 && video.pages[0].page > 1"> · P{{ video.pages[0].page }}</template></span>
      </div>
      <div class="actions" @dblclick.stop>
        <button class="icon-btn" title="加入播放队列" @click="enqueue(video, i)"><Check v-if="added === i" class="text-bili-hot"/><Plus v-else /></button>
        <button class="icon-btn" title="添加到歌单" @click="emit('add-to-playlist', video)"><ListPlus /></button>
        <template v-if="playlist">
          <button class="icon-btn" title="上移" :disabled="editing || i === 0" @click="emit('edit-track', video, 'up')"><ArrowUp /></button>
          <button class="icon-btn" title="下移" :disabled="editing || i === videos.length - 1" @click="emit('edit-track', video, 'down')"><ArrowDown /></button>
          <button class="icon-btn remove" title="从歌单移除" :disabled="editing" @click="emit('edit-track', video, 'remove')"><ListMinus /></button>
        </template>
        <template v-else-if="!compact">
          <button v-if="!showDelete" class="icon-btn" title="查看选集/分P" @click="emit('open-pages', video)"><ListMusic /></button>
          <button v-if="!showDelete" class="icon-btn" :class="{ prominent: downloadIntent }" title="一键缓存整张合集" @click="emit('cache-all', video)">
            <Download /><span v-if="downloadIntent">缓存合集</span>
          </button>
          <button v-else class="icon-btn" title="删除此缓存" @click="emit('delete-item', i)"><Trash2 /></button>
        </template>
        <template v-else>
          <button class="icon-btn" title="更多操作" @click="menu = i"><Ellipsis /></button>
          <template v-if="menu === i">
            <button class="fixed inset-0 z-10 cursor-default" aria-label="关闭更多操作" @click="menu = -1"></button>
            <div class="track-menu">
              <button @click="menu = -1; emit('open-pages', video)"><ListMusic />查看分 P</button>
              <button @click="menu = -1; emit('cache-all', video)"><Download />缓存合集</button>
            </div>
          </template>
        </template>
      </div>
      <span class="time">{{ formatDuration(video.pages[0]?.duration ?? video.duration) }}</span>
    </div>
  </div>
</template>

<style scoped>
.track { position:relative; grid-template-columns:auto minmax(0,1fr) auto 4.9em; align-items:center; padding:clamp(8px,.75vw,16px) .3vw; gap:1vw; border-bottom:1px solid #ffffff0e; }
.track:hover { background:#ffffff05; }
.cover { position:relative; width:clamp(40px,3.9vw,70px); aspect-ratio:1; border-radius:13%; overflow:hidden; background:#242432; }
.cover > * { position:absolute; inset:0; width:100%; height:100%; object-fit:cover; }
.cover span { display:grid; place-items:center; background:#07071188; color:white; }
.cover .cover-play,.track:hover .now { display:none }
.track:hover .cover-play,.cover:focus-visible .cover-play { display:grid; }
.cover span svg { width:42%; height:42% }
.meta { min-width:0; display:flex; flex-direction:column; gap:.13em; }
.meta strong { font-size:1.07em; font-weight:600; }
.meta span { font-size:.9em; color:#abaaba; }
.active strong { color:var(--accent) }
.time { color:#d7d5e3; text-align:right; padding-right:.7vw; font-variant-numeric:tabular-nums; }
.actions { display:flex; gap:.65vw; position:relative; color:#dddae9; }
.actions .remove:not(:disabled):hover { color:#ffa5b7; }
.actions .prominent { display:flex; width:auto; font-size:.95em; gap:6px; color:var(--accent); padding:0 8px; }
.track-menu { display:grid; gap:2px; position:absolute; right:0; bottom:100%; width:max-content; background:#21212f; border:1px solid #383746; border-radius:12px; padding:5px; z-index:11; box-shadow:0 8px 30px #0006 }
.track-menu button { display:flex; align-items:center; gap:8px; padding:8px 14px; border-radius:7px; }
.track-menu svg { width:1.1em; height:1.1em; }
.track-menu button:hover { background:#353445; }
.meta,.meta strong,.meta span { max-width:100%; }
.compact .cover { width:clamp(38px,3.72vw,68px); }
.compact .track { padding:.65vw .3vw; gap:1.32vw; }
.compact .meta span { font-size:.88em }
</style>
