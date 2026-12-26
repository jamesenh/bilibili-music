<script setup lang="ts">
/** 发现首页使用本地主题插画，点击后复用搜索和合集选择流程，不自动请求推荐数据。 */
import { computed, ref } from 'vue'
import { AudioLines, ChevronRight, Download, Play, RefreshCw } from 'lucide-vue-next'
import Artwork from './Artwork.vue'
import TrackTable from './TrackTable.vue'
import type { Video } from '@/types/music'

defineProps<{ recent: Video[] }>()
const emit = defineEmits<{
  search: [query: string, intent?: 'play' | 'download']
  history: []
  play: [video: Video, pageIndex?: number]
  pages: [video: Video]
  cache: [video: Video]
  /** 将最近播放中的指定分 P 加入本机歌单。 */
  'add-to-playlist': [video: Video]
}>()

/** 主题只提供搜索词，不伪造合集编号或曲目数。 */
const features = [
  { title: '蓝调时刻', subtitle: '城市夜行曲 · 氛围音乐', query: '城市夜行 氛围音乐 合集', art: 'dusk' },
  { title: '海风来信', subtitle: '夏日列车 · 动漫原声', query: '夏日 动漫原声 合集', art: 'train' },
  { title: '深夜漫游', subtitle: '窗边夜色 · Lo-Fi 节拍', query: '深夜 Lo-Fi 合集', art: 'loft' },
]
/** 音乐主题仅触发用户主动搜索，切换批次不消耗网络请求。 */
const groups = [
  [['华语流行', 'sea'], ['摇滚现场', 'stage'], ['动漫原声', 'train'], ['慵懒爵士', 'jazz'], ['深夜 Lo-Fi', 'loft']],
  [['轻音乐', 'tree'], ['日系纯音乐', 'train'], ['古典钢琴', 'hills'], ['复古蓝调', 'jazz'], ['演唱会', 'stage']],
  [['电子音乐', 'stage'], ['独立民谣', 'sea'], ['放松助眠', 'loft'], ['器乐演奏', 'tree'], ['电影原声', 'train']],
]
const slide = ref(0)
const batch = ref(0)
const feature = computed(() => features[slide.value])
</script>

<template>
  <section class="discovery">
    <div class="feature" :class="feature.art">
      <div class="feature-scene"><Artwork :name="feature.art" /></div>
      <div class="feature-info">
        <div class="eyebrow"><AudioLines /> 精选合集</div>
        <h1>{{ feature.title }}</h1>
        <p>{{ feature.subtitle }}</p>
        <div class="feature-actions">
          <button class="primary" title="查找并选择要播放的合集" @click="emit('search', feature.query, 'play')">
            <Play fill="currentColor" />播放合集
          </button>
          <button class="round" aria-label="下载合集" title="查找并选择要缓存的合集" @click="emit('search', feature.query, 'download')">
            <Download />
          </button>
        </div>
      </div>
      <div class="dots">
        <button v-for="(item,i) in features" :key="item.art" :aria-label="item.title"
          :aria-pressed="i === slide" @click="slide = i" />
      </div>
    </div>
    <div class="section-title">
      <h2>探索音乐</h2>
      <button @click="batch = (batch + 1) % groups.length"><RefreshCw />换一批</button>
    </div>
    <div class="genres">
      <button v-for="[label, art] in groups[batch]" :key="label" :title="'搜索' + label" @click="emit('search', label)">
        <span><Artwork :name="art" /></span>
        <strong>{{ label }}</strong>
      </button>
    </div>
    <div class="section-title recent-heading">
      <h2>最近播放</h2>
      <button @click="emit('history')">查看全部 <ChevronRight /></button>
    </div>
    <TrackTable v-if="recent.length" :videos="recent.slice(0,5)" compact
      @add-to-playlist="emit('add-to-playlist', $event)"
      @play="(video, i) => emit('play', video, i)" @open-pages="emit('pages', $event)" @cache-all="emit('cache', $event)" />
    <p v-else class="recent-empty">暂无播放记录</p>
  </section>
</template>

<style scoped>
.discovery { container-type:inline-size; }
.feature { height:clamp(158px,22.95cqw,370px); position:relative; isolation:isolate; overflow:hidden; border-radius:clamp(14px,1.6cqw,26px); background:linear-gradient(120deg,#131835,#242247 48%,#15152c); }
.feature.dusk { background:linear-gradient(148deg,#0e1226,#1d254b 29%,#131628 57%); }
.feature-scene { position:absolute; inset:0 0 0 auto; z-index:-2; width:77.35%; mask-image:linear-gradient(to right,transparent,#000 17%); }
.feature.dusk::after { content:""; z-index:-1; position:absolute; right:0; bottom:0; width:16%; height:28%; background:radial-gradient(ellipse 73% 78% at 76% 85%,#121423 34%,#121423ec 54%,transparent 100%); }
.feature:not(.dusk) .feature-scene { aspect-ratio:1; inset:50% 0 auto auto; transform:translateY(-50%); mask-image:linear-gradient(to right,transparent,#000 42%); }
.feature-info { position:absolute; left:4.1%; inset-block:0; display:flex; justify-content:center; align-items:flex-start; color:#faf9ff; flex-direction:column; }
.eyebrow,.feature-actions,.primary,.round,.dots,.section-title button { display:flex; align-items:center; }
.eyebrow { font-size:clamp(13px,1.46cqw,24px); font-weight:500; gap:1cqw; letter-spacing:.035em; }
.eyebrow svg { color:var(--accent); width:1.68em; height:1.68em; stroke-width:2.5; transform:skew(-6deg); }
.feature h1 { font-size:clamp(34px,4.32cqw,70px); margin:.7cqw 0 .6cqw; letter-spacing:.04em; line-height:1.25; font-weight:750; -webkit-text-stroke:.019em; }
.feature-info p { font-size:clamp(14px,1.61cqw,26px); letter-spacing:.05em; color:#e2e1ed; }
.feature-actions { gap:1.4cqw; margin-top:1.65cqw; }
.feature-actions button { font-size:clamp(14px,1.6cqw,27px); border-radius:100px; height:clamp(36px,4cqw,66px); justify-content:center; transition:filter .2s,background .2s; }
.primary { gap:.8cqw; color:#151424; background:var(--accent); font-weight:700; padding:0 2.14cqw; min-width:13.25cqw; }
.primary:hover { filter:brightness(1.1); }
.primary svg { width:1.1em; height:1.1em; }
.round { aspect-ratio:1; border:1px solid #e1e0ff70; background:#ffffff12; }
.round svg { width:1.15em; height:1.15em; }
.round:hover { background:#ffffff30; }
.dots { position:absolute; right:1.72%; bottom:4.5%; }
.dots button { padding:.7cqw .32cqw; }
.dots button::after { content:""; display:block; height:clamp(5px,.63cqw,10px); aspect-ratio:1; border-radius:12px; background:#ffffff8a; }
.dots button[aria-pressed=true]::after { aspect-ratio:3.3; background:white; }
.section-title { display:flex; align-items:center; justify-content:space-between; margin:1.75cqw 0 1.05cqw; }
.section-title h2 { font-weight:700; font-size:clamp(21px,2.43cqw,40px); line-height:1.4; }
.section-title button { color:#ceccda; gap:.54cqw; font-size:clamp(13px,1.32cqw,21px); padding:.3em .2em; }
.section-title button:hover,.genres button:hover { color:var(--accent); }
.section-title button svg { width:1.15em; height:1.15em; }
.genres { display:grid; grid-template-columns:repeat(5,minmax(0,1fr)); gap:1.55cqw; }
.genres button { min-width:0; text-align:left; }
.genres span { display:block; aspect-ratio:1.025; overflow:hidden; border-radius:clamp(8px,1.06cqw,17px); background:#232433; }
.genres svg { transition:transform .25s; }
.genres button:hover svg { transform:scale(1.045); }
.genres strong { display:block; font-size:clamp(14px,1.5cqw,24px); margin-top:.55cqw; font-weight:650; }
.recent-heading { margin:1.65cqw 0 0; border-bottom:1px solid #31313d; padding-bottom:.28cqw; }
.recent-heading h2 { font-size:clamp(18px,1.9cqw,31px); }
.recent-heading button { gap:.22cqw; }
@media (max-width:990px) {
  .recent-heading { margin-top:1.2cqw; }
  .feature h1 { font-size:4.4cqw; }
  .feature-actions button { height:34px; }
}
.recent-empty { color:#9694a9; font-size:.95em; padding:1.45cqw .2em; }
</style>
