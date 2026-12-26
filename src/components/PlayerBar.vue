<script setup lang="ts">
/** 展示当前曲目的封面、作者和进度，云存储按原文件播放。 */
import { ref, computed, watch } from 'vue'
import {
  Play,
  Pause,
  SkipBack,
  SkipForward,
  Repeat,
  Repeat1,
  Shuffle,
  Volume2,
  VolumeX,
  ListMusic,
  ListPlus,
  Layers,
  AudioLines,
  Loader2,
} from 'lucide-vue-next'
import Artwork from './Artwork.vue'
import SleepTimer from './SleepTimer.vue'
import { usePlayerStore } from '@/stores/player'
import { formatDuration } from '@/utils/format'
import { QUALITY_OPTIONS, type AudioQuality } from '@/types/music'

const player = usePlayerStore()

const emit = defineEmits<{
  (e: 'open-pages'): void
  /** 由主窗口记录点击时正在播放的分 P。 */
  (e: 'add-to-playlist'): void
}>()

const isDragging = ref(false)
const dragTime = ref(0)

// 进度百分比
const progressPercent = computed(() => {
  const current = isDragging.value ? dragTime.value : player.currentTime
  if (!player.duration || player.duration === 0) return 0
  return Math.max(0, Math.min(100, (current / player.duration) * 100))
})

/** 不同 R2 单曲的占位 cid 相同，切歌时按曲目标识和分 P 共同重置拖动预览。 */
watch([() => player.currentVideo?.bvid, () => player.currentPage?.cid], () => { isDragging.value = false })

/** 拖动过程中只更新界面，提交时一次性定位到目标时间。 */
function scrub(event: Event, commit: boolean) {
  dragTime.value = Number((event.target as HTMLInputElement).value)
  isDragging.value = !commit
  if (commit) player.seek(dragTime.value)
}

/** 音质选择使用期望档位，实际播放档位另在提示中展示。 */
function changeQuality(event: Event) {
  player.setQuality(Number((event.target as HTMLSelectElement).value) as AudioQuality)
}

const repeatTitle = computed(() => {
  if (player.playMode === 'single_loop') return '单曲循环，点击切换为顺序播放'
  if (player.playMode === 'list_loop') return '列表循环，点击切换为单曲循环'
  return '切换为列表循环'
})
</script>

<template>
  <footer class="player">
    <section class="playing">
      <div class="jacket">
        <Artwork name="tree" />
        <img v-if="player.displayCover" :key="player.displayCover" :src="player.displayCover" alt="" referrerpolicy="no-referrer"
          @error="($event.target as HTMLImageElement).hidden = true" />
      </div>
      <div class="min-w-0">
        <div class="song-name">
          <strong class="truncate" :title="player.displayTitle">{{ player.displayTitle }}</strong>
          <AudioLines v-if="player.isPlaying" class="text-bili-hot shrink-0" />
        </div>
        <div class="song-artist">
          <span class="truncate">{{ player.displayArtist }}</span>
          <button v-if="player.currentVideo && player.currentVideo.pages.length > 1" class="part" title="选择分P" @click="emit('open-pages')">
            <Layers />P{{ player.currentPageIndex + 1 }}/{{ player.currentVideo.pages.length }}
          </button>
        </div>
      </div>
      <button v-if="player.currentPage && !player.currentVideo?.r2Id" class="icon-btn shrink-0" title="将当前曲目添加到歌单" @click="emit('add-to-playlist')"><ListPlus /></button>
    </section>
    <section class="transport">
      <div class="controls">
        <button class="icon-btn" title="随机播放" :aria-pressed="player.playMode === 'shuffle'" @click="player.toggleShuffle()"><Shuffle /></button>
        <button class="icon-btn" title="上一首" @click="player.prevTrack()"><SkipBack fill="currentColor" /></button>
        <button class="play" :title="player.isResolving ? '正在缓冲音频' : player.isPlaying ? '暂停' : '播放'"
          @click="player.togglePlay()">
          <Loader2 v-if="player.isResolving" class="animate-spin"/>
          <Pause v-else-if="player.isPlaying" fill="currentColor" />
          <Play v-else fill="currentColor" class="translate-x-px" />
        </button>
        <button class="icon-btn" title="下一首" @click="player.nextTrack()"><SkipForward fill="currentColor" /></button>
        <button class="icon-btn" :title="repeatTitle" :aria-pressed="player.playMode.endsWith('_loop')" @click="player.toggleRepeat()">
          <Repeat1 v-if="player.playMode === 'single_loop'"/><Repeat v-else/>
        </button>
      </div>
      <div class="timeline">
        <span>{{ formatDuration(isDragging ? dragTime : player.currentTime) }}</span>
        <input type="range" aria-label="播放进度" min="0" :max="player.duration || 1" step="0.1"
          :disabled="!player.duration" :value="isDragging ? dragTime : player.currentTime"
          :style="{ '--filled': progressPercent + '%' }" @input="scrub($event, false)"
          @change="scrub($event, true)" @pointercancel="isDragging = false" @blur="isDragging = false"/>
        <span>{{ formatDuration(player.duration) }}</span>
      </div>
    </section>
    <section class="tools">
      <span v-if="player.currentVideo?.r2Id" class="text-neutral-400 whitespace-nowrap" title="播放云存储原文件">原音</span>
      <label v-else class="quality" :title="'切换音质 · ' + (QUALITY_OPTIONS.find(q => q.id === (player.actualQualityId || player.quality))?.label || '自动')">
        {{ QUALITY_OPTIONS.find(q => q.id === player.quality)?.label.split(' ')[1] }}
        <select aria-label="选择音质" :value="player.quality" @change="changeQuality">
          <option v-for="q in QUALITY_OPTIONS" :key="q.id" :value="q.id">{{ q.label }}</option>
        </select>
      </label>
      <div class="volume">
        <button class="icon-btn" :title="player.isMuted || !player.volume ? '取消静音' : '静音'"
          :aria-pressed="player.isMuted || !player.volume" @click="player.toggleMute()">
          <VolumeX v-if="player.isMuted || !player.volume" /><Volume2 v-else />
        </button>
        <input v-model.number="player.volume" :style="{ '--filled': player.volume * 100 + '%' }"
          type="range" aria-label="音量" min="0" max="1" step="0.01" />
      </div>
      <SleepTimer />
      <button class="queue-toggle" title="播放队列" :aria-pressed="player.isQueueOpen" @click="player.isQueueOpen = !player.isQueueOpen">
        <ListMusic />{{ player.queue.length }}
      </button>
    </section>
  </footer>
</template>

<style scoped>
.player { grid-area:player; position:relative; z-index:31; display:grid; align-items:center; grid-template-columns:minmax(0,1fr) 42.3% minmax(0,1fr); gap:2vw; padding:0 1.7vw; border-top:1px solid #444450; background:#17171f; }
.playing,.song-name,.song-artist,.controls,.timeline,.tools,.volume,.queue-toggle,.part { display:flex; align-items:center; }
.playing { min-width:0; gap:1.34vw; }
.jacket { width:clamp(60px,5.95vw,115px); aspect-ratio:1.04; flex:none; position:relative; border-radius:10%; overflow:hidden; }
.jacket img { position:absolute; inset:0; width:100%; height:100%; object-fit:cover; }
.song-name { gap:1.4vw; font-size:var(--label); }
.song-name svg { width:1.2em; height:1.2em; }
.song-artist { color:#bfbecc; gap:.55vw; font-size:.93em; margin-top:.22em; }
.part { flex:none; color:var(--accent); gap:4px; font-size:.9em; }
.part svg { width:1em; height:1em }
.transport { padding-bottom:.96vw; min-width:0; display:grid; gap:clamp(3px,.4vw,8px); }
.controls { justify-content:center; gap:clamp(12px,1.82vw,33px); }
.controls .icon-btn { width:clamp(32px,2.6vw,53px); color:#f3f2fa; }
.controls .icon-btn:hover,.player [aria-pressed=true],.queue-toggle:hover { color:var(--accent); }
.play { display:grid; place-items:center; color:#100e1b; background:var(--accent); width:clamp(40px,3.48vw,68px); aspect-ratio:1; border-radius:50%; transition:transform .14s; }
.play:hover { transform:scale(1.05); }
.play:active { transform:scale(.97); }
.play svg { width:48%; height:48%; stroke-width:2.4; }
.timeline { gap:1.09vw; min-width:0; color:#e3e1f2; font:400 clamp(11px,.93vw,17px)/1.3 'Segoe UI',sans-serif; font-variant-numeric:tabular-nums; }
input[type=range] { height:1.25rem; flex:1; min-width:0; appearance:none; cursor:pointer; background:transparent; }
input[type=range]::-webkit-slider-runnable-track { height:clamp(3px,.29vw,6px); border-radius:9px; background:linear-gradient(90deg,var(--accent) var(--filled),#4a485b var(--filled)); }
input[type=range]::-webkit-slider-thumb { appearance:none; background:#f7f6ff; border-radius:50%; width:clamp(10px,.86vw,17px); aspect-ratio:1; margin-top:calc((clamp(3px,.29vw,6px) - clamp(10px,.86vw,17px)) / 2); }
/* 窄窗口先收紧间距和进度条两侧留白，给定时按钮、音量滑轨及多位数队列留出独立热区。 */
.tools { justify-content:flex-end; gap:clamp(7px,2.25vw - 13px,28px); }
.volume { gap:.45vw; min-width:0; }
.volume .icon-btn { flex:none; }
.volume input { width:8.6vw; min-width:44px; }
@media (max-width:1050px) {
  .player { grid-template-columns:minmax(0,1fr) 39% minmax(0,1fr); gap:1.45vw; }
}
.queue-toggle { font-weight:550; gap:.68vw; }
.queue-toggle svg { width:var(--icon); height:var(--icon); }
.quality { position:relative; min-width:4.65em; text-align:center; border:1px solid #bbb9cc; border-radius:6px; padding:.14em .58em; font-size:.97em; white-space:nowrap; }
.quality:hover,.quality:focus-within { border-color:var(--accent); color:var(--accent); }
.quality select { position:absolute; inset:0; opacity:0; width:100%; cursor:pointer; }
.quality option { background:#22222f; color:white; }
</style>
