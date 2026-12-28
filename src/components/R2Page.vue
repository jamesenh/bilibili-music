<script setup lang="ts">
/** 云存储页直接展示首个服务 Cloudflare R2 的连接、歌曲列表和上传偏好。 */
import { computed, ref, watch } from 'vue'
import {
  AudioLines, Check, ChevronDown, Cloud, CloudUpload, FileMusic, HardDrive,
  Loader2, LockKeyhole, Play, RefreshCw, Unplug, Upload,
} from 'lucide-vue-next'
import type { useR2Drive } from '@/composables/useR2Drive'
import { apiCloudCoverUrl } from '@/services/tauriBridge'
import { usePlayerStore } from '@/stores/player'
import type { CachedTrackItem } from '@/types/music'
import { formatDuration, formatSize } from '@/utils/format'
import { R2_AUDIO_EXTENSIONS, r2Video } from '@/utils/r2'
import Artwork from './Artwork.vue'

const props = defineProps<{
  /** 主窗口持有的连接和上传任务，页面关闭后独立运行。 */
  drive: ReturnType<typeof useR2Drive>
  /** 与本地缓存页共用的分 P 索引，上传时由后端重新检查文件。 */
  cached: CachedTrackItem[]
}>()

/** 播放、切歌、队列与当前高亮均以同一播放器为准。 */
const player = usePlayerStore()
/** 公开的连接参数只在未连接时填写，目录留空代表整个桶。 */
const accountId = ref('')
/** 目标桶名。 */
const bucket = ref('')
/** 桶内目录前缀。 */
const prefix = ref('')
/** 密钥只从密码框读取，避免进入响应式数据或访问记录。 */
const access = ref<HTMLInputElement>()
/** 提交后立即清空，即使校验失败也不留存。 */
const secret = ref<HTMLInputElement>()
/** 原生文件选择器只读取用户明确选择的文件。 */
const picker = ref<HTMLInputElement>()
/** 选择单首时才展开本地缓存，避免占用云盘列表空间。 */
const choosing = ref(false)
/** 连接成功后展示桶与目录，长前缀可悬停查看。 */
const folder = computed(() => {
  const status = props.drive.status
  return status ? [status.bucket, status.prefix].filter(Boolean).join('/') : ''
})
/** 统计当前云端音乐的总大小，封面等辅助文件不参与计算。 */
const bytes = computed(() => props.drive.tracks.reduce((sum, track) => sum + track.sizeBytes, 0))
/** 多页清单可能包含数万首，按批渲染行，播放仍按完整列表顺序进行。 */
const ROWS_PER_BATCH = 100
/** 当前允许显示的行数，页面销毁时重置。 */
const rowLimit = ref(ROWS_PER_BATCH)
/** 只为可见批次解析本地封面地址，无效标识不创建图片请求，行号与播放队列保持一致。 */
const visibleTracks = computed(() => props.drive.tracks.slice(0, rowLimit.value).map(track => ({
  ...track,
  /** 仅本机授权的封面可加载，空值展示本地插画。 */
  coverUrl: apiCloudCoverUrl(track.coverId),
})))

// 断开时恢复初始表单并清空目标桶，避免误将文件上传到上一次的目录。
watch(() => props.drive.status, current => {
  if (current) return
  choosing.value = false
  accountId.value = bucket.value = prefix.value = ''
})

/** 密钥不通过组件事件或日志传递，点击校验后直接交给桌面连接命令。 */
function connect(): void {
  if (!access.value || !secret.value || !props.drive.desktop || props.drive.changing || props.drive.loading) return
  void props.drive.change({
    accountId: accountId.value.trim(),
    bucket: bucket.value.trim(),
    prefix: prefix.value.trim(),
    accessKeyId: access.value.value.trim(),
    secretAccessKey: secret.value.value.trim(),
  })
  access.value.value = secret.value.value = ''
}

/** 立即释放选择框对文件的引用，以便取消或失败后重新选择同一批歌曲。 */
function picked(): void {
  if (!picker.value?.files) return
  const files = Array.from(picker.value.files)
  picker.value.value = ''
  if (files.length) void props.drive.upload(files)
}

/** 上传时锁定点击瞬间的缓存项，刷新或删除本地记录不会改变目标。 */
function uploadCached(items: CachedTrackItem[]): void {
  choosing.value = false
  void props.drive.upload(items)
}

/** 从选中的零起始行播放整份列表，只向播放器传递本地协议授权的封面地址。 */
function play(index: number): void {
  if (props.drive.changing) return
  const songs = props.drive.tracks.map(track => r2Video(track, apiCloudCoverUrl(track.coverId)))
  void player.playPlaylist(songs, index)
}
</script>

<template>
  <section class="r2-page" aria-labelledby="r2-heading">
    <header>
      <div class="art"><Artwork name="sea" /></div>
      <div class="min-w-0 flex-1">
        <h1 id="r2-heading"><Cloud />云存储<small>Cloudflare R2</small></h1>
        <p v-if="drive.status" class="location" :title="folder">
          <span class="truncate">{{ folder }}</span>
          <span class="shrink-0">· {{ drive.tracks.length }} 首 · {{ formatSize(bytes) }}</span>
        </p>
        <p v-else>连接存储桶，上传本地音乐或直接播放云端歌曲。</p>
      </div>
      <button v-if="drive.status || drive.error" id="r2-refresh" class="quiet"
        :disabled="drive.changing || drive.loading" @click="drive.open(true)">
        <RefreshCw :class="{ 'animate-spin': drive.loading }" />刷新
      </button>
      <button v-if="drive.status || drive.restoreFailed" id="r2-disconnect" class="quiet" :disabled="!drive.canDisconnect"
        title="清除本机保存的 R2 连接和队列中的云盘歌曲，保留云端文件" @click="drive.change(null)">
        <Unplug />{{ drive.status ? '断开并忘记' : '清除已保存的连接' }}
      </button>
    </header>

    <p v-if="drive.error" role="alert" class="error">{{ drive.error }}</p>
    <form v-if="!drive.status" autocomplete="off" :spellcheck="false" @submit.prevent="connect">
      <h2>连接存储桶</h2>
      <p v-if="drive.desktop">请使用默认辖区的存储桶。在 Cloudflare 的 R2 概览中创建密钥，只授权目标桶，上传需要对象读写权限。</p>
      <p v-else>请在桌面客户端中连接云盘。浏览器预览不接收凭据。</p>
      <fieldset :disabled="!drive.desktop || drive.changing || drive.loading">
        <label class="wide">账户 ID
          <input id="r2-account" v-model="accountId" required placeholder="Cloudflare Account ID" />
        </label>
        <label>存储桶名称
          <input id="r2-bucket" v-model="bucket" required placeholder="例如 my-music" />
        </label>
        <label>目录前缀（可选）
          <input id="r2-prefix" v-model="prefix" placeholder="留空使用整个桶" />
        </label>
        <label>访问密钥 ID
          <input id="r2-access" ref="access" type="password" autocomplete="off" required placeholder="Access Key ID" />
        </label>
        <label>访问密钥
          <input id="r2-secret" ref="secret" type="password" autocomplete="off" required placeholder="Secret Access Key" />
        </label>
        <div class="wide row">
          <button id="r2-connect" class="primary" type="submit">
            <Loader2 v-if="drive.changing || drive.loading" class="animate-spin" /><Cloud v-else />
            {{ drive.changing ? '正在连接…' : drive.loading ? '正在读取…' : '连接云盘' }}
          </button>
          <p v-if="drive.desktop" class="privacy"><LockKeyhole />连接成功后，密钥存入系统凭据库。重启自动连接，断开时清除。</p>
        </div>
      </fieldset>
    </form>

    <template v-else>
      <div class="row actions">
        <button id="r2-play-all" class="primary" :disabled="!drive.tracks.length || drive.changing" @click="play(0)">
          <Play fill="currentColor" />播放全部
        </button>
        <button :disabled="!drive.canUpload" @click="picker?.click()"><Upload />上传文件</button>
        <input id="r2-files" ref="picker" type="file" hidden multiple :accept="R2_AUDIO_EXTENSIONS.join(',')"
          :disabled="!drive.canUpload" @change="picked" />
        <div class="split">
          <button id="r2-upload-cache" :disabled="!drive.canUpload || !cached.length" @click="uploadCached(cached)">
            <HardDrive />一键上传缓存（{{ cached.length }}）
          </button>
          <button :aria-expanded="choosing" title="挑选本地缓存单曲" aria-label="挑选本地缓存单曲"
            :disabled="!cached.length" @click="choosing = !choosing"><ChevronDown /></button>
        </div>
        <button id="r2-auto-cache" type="button" role="switch" :aria-checked="!!drive.status.autoCache"
          :disabled="drive.changing || drive.savingAuto || !drive.status.connectionId"
          aria-describedby="r2-auto-hint" @click="drive.setAutoCache(!drive.status.autoCache)">
          <span aria-hidden="true"></span>自动缓存
        </button>
      </div>
      <p class="hint" id="r2-auto-hint">开启后，播放的 B 站歌曲会自动上传到此目录。仅上传有权存储的音频，每首最多 512 MiB，同名跳过。</p>
      <div v-if="drive.message" role="status" class="row progress" :class="{ error: drive.paused || !drive.total }">
        <Loader2 v-if="drive.uploading" class="animate-spin" />
        <Check v-else-if="drive.total && !drive.paused" />
        <div class="min-w-0 flex-1">
          <div :class="{ truncate: drive.uploading }" :title="drive.message">{{ drive.message }}</div>
          <p v-if="drive.total">已上传 {{ drive.uploaded }} 首 · 跳过 {{ drive.skipped }} 首</p>
        </div>
        <button v-if="drive.paused" :disabled="drive.changing" @click="drive.resume()">重试</button>
        <button v-if="drive.uploading || drive.paused" :disabled="drive.stopping || drive.changing" @click="drive.stop()">
          {{ drive.stopping ? '等待本首完成…' : '取消后续' }}
        </button>
      </div>
      <section v-if="cached.length && choosing" class="cache" aria-label="挑选本地缓存单曲">
        <div v-for="item in cached" :key="item.fileName" class="row">
          <span class="truncate flex-1" :title="item.title">{{ item.part || item.title }}</span>
          <p>P{{ item.pageIndex }} · {{ formatSize(item.sizeBytes) }}</p>
          <button :disabled="!drive.canUpload" @click="uploadCached([item])"><CloudUpload />上传</button>
        </div>
      </section>

      <div v-if="!drive.tracks.length && !drive.error" class="empty">
        <Loader2 v-if="drive.loading" class="animate-spin" /><FileMusic v-else />
        <h2>{{ drive.loading ? '正在读取歌曲…' : '当前目录还没有歌曲' }}</h2>
        <p v-if="!drive.loading">上传 MP3、M4A、AAC、FLAC、OGG、OPUS 或 WAV 文件后即可在这里播放。</p>
      </div>
      <div v-for="(track, index) in visibleTracks" :key="track.id" class="r2-track row"
        :class="{ active: player.currentVideo?.r2Id === track.id }" @dblclick="play(index)">
        <button class="play-track" :title="'播放 ' + track.title" :disabled="drive.changing" @click="play(index)" @dblclick.stop>
          <Artwork name="clouds" />
          <img v-if="track.coverUrl" :key="track.coverId" :src="track.coverUrl" alt="" loading="lazy"
            referrerpolicy="no-referrer" @error="($event.target as HTMLImageElement).hidden = true" />
          <span class="overlay" :class="{ now: player.currentVideo?.r2Id === track.id && player.isPlaying }">
            <AudioLines v-if="player.currentVideo?.r2Id === track.id && player.isPlaying" />
            <Play v-else fill="currentColor" />
          </span>
        </button>
        <div class="min-w-0 flex-1">
          <h3 class="truncate" :title="track.title">{{ track.title }}</h3>
          <p class="location" :title="track.key">
            <span class="artist truncate">{{ track.artist?.trim() || '未知作者' }}</span>
            <span class="truncate">· {{ track.key }}</span>
          </p>
        </div>
        <span>{{ formatSize(track.sizeBytes) }}</span>
        <span class="duration">{{ track.duration && track.duration > 0 ? formatDuration(track.duration) : '—' }}</span>
      </div>
      <button v-if="drive.tracks.length > rowLimit" class="mx-auto my-4" @click="rowLimit += ROWS_PER_BATCH">
        <ChevronDown />显示更多（已显示 {{ rowLimit }} / {{ drive.tracks.length }} 首）
      </button>
    </template>
  </section>
</template>

<style scoped>
/* 最小窗口中表单保持两列，长桶名与对象路径均在可用宽度内截断。 */
.r2-page { padding:1.4vw 0; font-variant-numeric:tabular-nums; }
header,.row,button,h1,.privacy,.location,.split { display:flex; align-items:center; gap:.8em; }
header { border-bottom:1px solid #33323f; padding-bottom:1.25em; }
.art { width:clamp(58px,5.8vw,102px); aspect-ratio:1; border-radius:18%; overflow:hidden; margin-right:.4em; }
h1 { font-size:1.65em; font-weight:700; gap:.4em; margin-bottom:.15em; }
h1 small { color:#c6b0fb; font-size:.58em; font-weight:500; background:#272339; border-radius:.6em; padding:.25em .6em; }
h1 svg,.privacy svg,.active h3,.active button { color:var(--accent); }
h2 { font-size:1.2em; font-weight:600; margin-bottom:.45em; }
h3 { font-size:1.06em; font-weight:600; }
p { color:#b9b6ce; font-size:.95em; }
.location { gap:.5em; }
svg.lucide { width:1.14em; height:1.14em; flex:none; }
button { padding:.58em 1.15em; gap:.5em; border-radius:2em; background:#262633; white-space:nowrap; }
button:not(:disabled):hover { filter:brightness(1.2); color:white; }
button.quiet { padding:.55em .65em; background:none; color:#bdb9d2; }
button.quiet:not(:disabled):hover { color:var(--accent); background:#1d1c29; }
button.primary,button.primary:not(:disabled):hover { font-weight:650; background:var(--accent); color:#151424; }
form { max-width:54em; margin:1.6em auto; padding:1.7em 2em; border:1px solid #333340; background:#15151e; border-radius:1.3em; }
fieldset { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:1.1em 1.5em; margin-top:1.4em; }
.wide { grid-column:1 / -1; }
label { display:grid; gap:.45em; color:#e6e4f1; }
input { min-width:0; padding:.68em .9em; background:#0f0f17; border:1px solid #3b394a; border-radius:.7em; }
input:focus { outline:none; border-color:var(--accent); }
/* WebView2 的密码显示按钮可能在共享屏幕时泄露密钥。 */
input[type=password]::-ms-reveal { display:none; }
fieldset .row { margin-top:.6em; gap:1.1em; }
.privacy { font-size:.9em; gap:.35em; }
.actions { margin:1.3em 0 .7em; flex-wrap:wrap; }
/* 开关同时提供可见状态和原生按钮的键盘操作，未确认启用前不发起上传。 */
#r2-auto-cache { margin-left:auto; padding-inline:.3em; background:none; }
#r2-auto-cache span { width:2.55em; height:1.46em; padding:.2em; background:#565264; border-radius:2em; }
#r2-auto-cache span::before { content:""; display:block; width:1.06em; height:1.06em; border-radius:50%; background:white; transition:transform .15s; }
#r2-auto-cache[aria-checked=true] span { background:var(--accent); }
#r2-auto-cache[aria-checked=true] span::before { transform:translateX(1.09em); background:#21182e; }
.split { gap:1px; }
.split button:first-child { border-radius:2em 0 0 2em; padding-right:.4em; }
.split button:last-child { border-radius:0 2em 2em 0; padding:.76em .8em; }
.split button[aria-expanded=true] { color:var(--accent); }
.split button[aria-expanded=true] svg { transform:rotate(180deg); }
.hint { margin-bottom:1.1em; font-size:.91em; }
.progress,.error,.cache { margin:.85em 0; padding:.9em 1.1em; border-radius:.8em; background:#1d1c2b; overflow-wrap:anywhere; }
.progress { color:#d5c0ff; }
.error { color:#ffadbc; background:#371d2a; }
/* 单首缓存选择区单独滚动，避免数百条缓存将云盘列表挤出窗口。 */
.cache { max-height:35vh; overflow-y:auto; padding-block:.35em; }
.cache .row { padding:.35em 0; }
.cache button { background:#323142; font-size:.92em; }
.empty { text-align:center; margin:6vw 0; }
.empty svg { width:2.6em; height:2.6em; color:var(--accent); margin:0 auto 1em; }
.r2-track { border-bottom:1px solid #ffffff0e; padding:.7em .6em; gap:1em; }
.r2-track:hover { background:#ffffff05; }
.play-track { position:relative; overflow:hidden; flex:none; border-radius:14%; padding:0; width:3.15em; aspect-ratio:1; }
.play-track > * { position:absolute; inset:0; width:100%; height:100%; object-fit:cover; }
.overlay { display:grid; place-items:center; color:white; background:#07071188; opacity:0; }
.r2-track:hover .overlay,.play-track:focus-visible .overlay,.overlay.now { opacity:1; }
.overlay svg { width:1.32em; height:1.32em; }
.r2-track p { font-size:.9em; color:#a5a3b7; margin-top:.1em; }
.r2-track .artist { max-width:55%; flex:none; color:#cfccdc; }
.r2-track > span { color:#c9c7d6; }
.duration { min-width:5em; text-align:right; }
</style>
