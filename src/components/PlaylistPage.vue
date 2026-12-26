<script setup lang="ts">
/** 展示自定义歌单的封面、总时长和有序曲目，编辑与播放交由上层分别处理。 */
import { computed } from 'vue'
import { ListMusic, ListPlus, Pencil, Play, Search, Trash2 } from 'lucide-vue-next'
import type { PlaylistDirection, PlaylistSummary, Video } from '@/types/music'
import { formatDuration } from '@/utils/format'
import Artwork from './Artwork.vue'
import TrackTable from './TrackTable.vue'

const props = defineProps<{
  /** 当前本机歌单的名称及曲目数。 */
  list: PlaylistSummary
  /** 已关联可用缓存音质的单分 P 视频。 */
  tracks: Video[]
  /** 正在读取曲目。 */
  loading: boolean
  /** 读取失败的中文提示，成功时为空。 */
  error: string
  /** 写入期间禁止重复提交。 */
  busy: boolean
}>()
const emit = defineEmits<{
  /** 从指定的零起始行开始播放歌单。 */
  play: [index: number]
  /** 仅修改本机歌单内的曲目关联。 */
  edit: [video: Video, action: PlaylistDirection | 'remove']
  /** 将该分 P 另存到其他歌单。 */
  add: [video: Video]
  /** 确认后重命名或删除当前歌单。 */
  manage: [action: 'rename' | 'delete', list: PlaylistSummary]
  /** 重试读取当前歌单。 */
  retry: []
  /** 聚焦主窗口搜索框，方便给空歌单选曲。 */
  search: []
}>()

/** 只累加歌单中的分 P 时长，单位为秒。 */
const duration = computed(() => props.tracks.reduce((sum, video) => sum + video.pages[0].duration, 0))
/** 取首曲封面，无可用图片时展示本地插画。 */
const cover = computed(() => props.tracks[0]?.pic)
</script>

<template>
  <section class="playlist-page">
    <header>
      <div class="art">
        <Artwork name="loft" />
        <img v-if="cover" :key="cover" :src="cover" referrerpolicy="no-referrer" alt="" @error="($event.target as HTMLImageElement).hidden = true" />
      </div>
      <div class="details">
        <p><ListMusic />本地歌单</p>
        <h1 class="truncate" :title="list.name">{{ list.name }}</h1>
        <p>{{ list.trackCount }} 首<template v-if="tracks.length"> · {{ formatDuration(duration) }}</template></p>
        <div class="controls">
          <button v-if="tracks.length" class="primary" :disabled="busy" title="用歌单替换当前队列并播放" @click="emit('play', 0)">
            <Play fill="currentColor" />播放全部
          </button>
          <button v-else-if="!loading && !error" class="primary" @click="emit('search')"><Search />搜索歌曲</button>
          <button title="重命名歌单" :disabled="busy" @click="emit('manage', 'rename', list)"><Pencil />重命名</button>
          <button title="删除歌单" :disabled="busy" @click="emit('manage', 'delete', list)"><Trash2 />删除</button>
        </div>
      </div>
    </header>
    <div v-if="error" class="empty" role="alert">{{ error }}<button @click="emit('retry')">重新加载</button></div>
    <div v-else-if="loading" class="empty">正在读取歌单…</div>
    <div v-else-if="!tracks.length" class="empty">
      <ListPlus />
      <h2>还没有歌曲</h2>
      <p>在搜索结果、最近播放或本地缓存中，点击「添加到歌单」即可选曲。</p>
    </div>
    <TrackTable v-else :videos="tracks" playlist :editing="busy" @play-from="emit('play', $event)"
      @edit-track="(video, action) => emit('edit', video, action)" @add-to-playlist="emit('add', $event)" />
  </section>
</template>

<style scoped>
/* 在最小桌面宽度下仍给操作区留出空间，长歌单名可悬停查看。 */
.playlist-page { padding:1.35vw 0; }
header { display:flex; align-items:center; gap:2vw; border-bottom:1px solid #33323f; padding-bottom:1.6vw; margin-bottom:.5em; }
.art { width:clamp(142px,14vw,232px); aspect-ratio:1; flex:none; position:relative; border-radius:10%; overflow:hidden; }
.art img { position:absolute; inset:0; width:100%; height:100%; object-fit:cover; }
.details { min-width:0; }
.details p,.controls,button { display:flex; align-items:center; gap:.52em; }
.details p { color:#bdbace; font-variant-numeric:tabular-nums; }
.details p:first-child,.empty button { color:var(--accent); }
h1 { font-size:clamp(24px,2.55vw,44px); line-height:1.3; font-weight:700; margin:.15em 0; }
.controls { margin-top:1em; gap:.8em; }
button { padding:.54em 1.2em; border-radius:2em; background:#242430; }
button:not(:disabled):hover { filter:brightness(1.18); }
.primary { background:var(--accent); font-weight:650; color:#151424; }
svg { width:1.12em; height:1.12em; }
.empty { margin:5vw auto; text-align:center; color:#b2aec4; display:grid; justify-items:center; gap:.72em; }
.empty > svg { color:var(--accent); width:2.6em; height:2.6em; }
.empty h2 { font-weight:600; font-size:1.23em; color:#eeeafc; }
</style>
