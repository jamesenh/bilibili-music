<script setup lang="ts">
/** 固定侧栏提供独立的本机曲库和云盘入口，收藏夹按用户勾选结果展示。 */
import { ref } from 'vue'
import {
  Compass, Download, Clock, RefreshCw, FolderClosed, Lock, ChevronRight, LogIn, FolderOpen,
  FileDown, Plus, ListMusic, Pencil, EyeOff, Cloud,
} from 'lucide-vue-next'
import type { FavFolder, PlaylistSummary } from '@/types/music'
import Artwork from './Artwork.vue'

defineProps<{
  currentNav: string
  /** 按账号隐藏设置过滤后的侧栏列表。 */
  favFolders: FavFolder[]
  /** 完整列表非空时始终允许编辑，区分无收藏夹与已全部隐藏。 */
  hasFavFolders: boolean
  /** 读取设置或刷新列表时暂停编辑与重复请求。 */
  favLoading: boolean
  /** 读取失败时显示重试提示，仍保留已有列表。 */
  favError: string
  loggedIn: boolean
  cachedSizeStr: string
  activeTasks: number
  /** 本机歌单按新建时间倒序排列。 */
  playlists: PlaylistSummary[]
  /** 读取失败时展示重试操作。 */
  playlistError: boolean
}>()
const emit = defineEmits<{
  'change-nav': [nav: string]
  'refresh-favs': []
  /** 打开本机收藏夹显示设置。 */
  'edit-favs': []
  'open-logs': []
  'export-logs': []
  'open-account': []
  /** 在主窗口打开新建弹窗。 */
  'create-playlist': []
  /** 重新读取本地曲库摘要。 */
  'refresh-playlists': []
}>()
const logsOpen = ref(false)
/** 云存储入口独立于服务商、B 站账号和收藏夹，未登录也可进入。 */
const links = [
  { id: 'discover', label: '音乐发现', icon: Compass },
  { id: 'history', label: '最近播放', icon: Clock },
  { id: 'cache', label: '本地缓存', icon: Download },
  { id: 'cloud-storage', label: '云存储', icon: Cloud },
]
/** 收藏夹接口未提供封面，依次使用本地插画。 */
const covers = ['clouds', 'moon', 'show', 'hills']
</script>

<template>
  <aside class="rail">
    <div class="brand" data-tauri-drag-region>
      <svg viewBox="0 0 54 45" aria-hidden="true">
        <path d="M1 44 13 6Q15 0 24 1L12 38Q10 45 1 44ZM15 44 25 13Q27 7 35 8L26 37Q24 44 15 44ZM29 40 35 21Q37 15 45 16L40 32Q38 40 29 40ZM43 36 46 25Q48 20 54 21L52 29Q50 35 43 36Z" fill="currentColor"/>
      </svg>
      <span>BiliMusic</span>
    </div>
    <nav aria-label="音乐导航">
      <button v-for="link in links" :key="link.id" class="rail-link"
        :aria-current="currentNav === link.id ? 'page' : undefined"
        :title="link.id === 'cache' ? '已缓存 ' + cachedSizeStr : link.label"
        @click="emit('change-nav', link.id)">
        <component :is="link.icon" />{{ link.label }}
        <span v-if="link.id === 'cache' && activeTasks" class="task-count">{{ activeTasks }}</span>
      </button>
    </nav>
    <div class="folder-list">
      <div class="fav-heading">
        <span>我的歌单</span>
        <button class="icon-btn" title="新建歌单" @click="emit('create-playlist')"><Plus /></button>
      </div>
      <button v-if="playlistError" class="folder-link login-link" @click="emit('refresh-playlists')">
        <RefreshCw class="w-4 h-4" />读取失败，重试
      </button>
      <button v-else-if="!playlists.length" class="folder-link login-link" @click="emit('create-playlist')">
        <ListMusic class="w-4 h-4" />新建歌单
      </button>
      <button v-for="list in playlists" :key="list.id" class="folder-link local-list"
        :aria-current="currentNav === 'playlist-' + list.id ? 'page' : undefined"
        :title="list.name + ' · ' + list.trackCount + ' 首'" @click="emit('change-nav', 'playlist-' + list.id)">
        <ListMusic /><span class="truncate">{{ list.name }}</span><small>{{ list.trackCount }}</small>
      </button>
      <div class="fav-heading">
        <span>B 站收藏夹</span>
        <div class="fav-actions">
          <button v-if="loggedIn && hasFavFolders" class="icon-btn" title="编辑收藏夹显示"
            aria-label="编辑收藏夹显示" :disabled="favLoading" @click="emit('edit-favs')"><Pencil /></button>
          <button class="icon-btn" title="刷新收藏夹" :disabled="favLoading"
            @click="loggedIn ? emit('refresh-favs') : emit('open-account')">
            <RefreshCw :class="{ 'animate-spin': favLoading }" />
          </button>
        </div>
      </div>
      <button v-for="(folder, i) in favFolders" :key="folder.id" class="folder-link"
        :aria-current="currentNav === 'fav-' + folder.id ? 'page' : undefined"
        :title="folder.title + ' · ' + folder.mediaCount + ' 项'" @click="emit('change-nav', 'fav-' + folder.id)">
        <span class="mini-cover"><Artwork :name="covers[i % covers.length]" /></span>
        <span class="truncate">{{ folder.title || '未命名收藏夹' }}</span>
        <!-- 小锁说明收藏夹在 B 站的公开状态，登录的所有者仍可打开。 -->
        <Lock v-if="folder.isPrivate" class="w-3 h-3 shrink-0" aria-label="私密收藏夹" />
      </button>
      <button v-if="!loggedIn" class="folder-link login-link" @click="emit('open-account')">
        <LogIn class="w-4 h-4" />登录查看收藏夹
      </button>
      <button v-else-if="favError" class="folder-link login-link" @click="emit('refresh-favs')">
        {{ favError }}，重试
      </button>
      <p v-else-if="favLoading && !hasFavFolders" class="empty-folders">正在加载收藏夹…</p>
      <button v-else-if="hasFavFolders && !favFolders.length" class="folder-link login-link"
        :disabled="favLoading" @click="emit('edit-favs')">
        <EyeOff class="w-4 h-4" />已全部隐藏，编辑
      </button>
      <p v-else-if="!hasFavFolders" class="empty-folders">暂无收藏夹</p>
    </div>
    <div class="logs" @keydown.esc="logsOpen = false">
      <template v-if="logsOpen">
        <button class="fixed inset-0 z-20 cursor-default" aria-label="收起日志管理" @click="logsOpen = false"></button>
        <div class="log-menu">
          <button @click="logsOpen = false; emit('open-logs')"><FolderOpen />打开日志目录</button>
          <button @click="logsOpen = false; emit('export-logs')"><FileDown />导出日志</button>
        </div>
      </template>
      <button class="log-link" :aria-expanded="logsOpen" @click="logsOpen = !logsOpen">
        <FolderClosed />日志管理<ChevronRight class="reveal" />
      </button>
    </div>
  </aside>
</template>

<style scoped>
.rail { grid-area: rail; display:flex; flex-direction:column; min-height:0; background:#101017; border-right:1px solid #31313d; padding:0 .62vw; }
.brand { display:flex; align-items:center; gap:.52vw; height:clamp(72px,6.55vw,118px); padding-left:1.16vw; font:750 clamp(22px,2.02vw,38px)/1 'Segoe UI',sans-serif; letter-spacing:-.045em; }
.brand > * { pointer-events:none }
.brand svg { width:clamp(35px,3.4vw,65px); color:var(--accent); }
nav { margin-top:.74vw; display:grid; gap:.23vw; }
.rail-link,.folder-link,.log-link,.log-menu button { display:flex; align-items:center; width:100%; gap:1.13vw; text-align:left; border-radius:clamp(7px,.65vw,12px); transition:background .16s; }
.rail-link { height:clamp(40px,3.39vw,65px); padding:0 1.5vw; font-size:var(--label); font-weight:500; }
.rail-link svg { width:var(--icon); height:var(--icon); }
.rail button:not(.fixed):hover { background:#21212c; color:white }
.rail [aria-current=page],.rail [aria-current=page]:hover { background:#2d2846; color:#c0a5ff; font-weight:650 }
.task-count { margin-left:auto; font-size:.8em; color:var(--accent) }
.fav-heading { display:flex; align-items:center; justify-content:space-between; margin:1.08vw .7vw .45vw; padding:.95vw .24vw .32vw; border-top:1px solid #393947; color:#bcbaca; font-weight:500; }
.fav-heading svg { width:1.22em; height:1.22em; }
/* 最小窗口下并排保留两个独立热区，避免把编辑和刷新挤到下一行。 */
.fav-actions { display:flex; flex:none; }
/* 歌单和收藏夹共用滚动区，避免长列表把日志入口和底部播放器推出窗口。 */
.folder-list { min-height:0; flex:1; overflow-y:auto; }
.local-list { min-height:clamp(36px,3vw,56px); }
.local-list svg { width:1.25em; height:1.25em; flex:none; color:#b7a5dc; }
.local-list small { margin-left:auto; color:#a7a2b8; font-variant-numeric:tabular-nums; }
.folder-link { padding:.51vw 1vw; font-size:clamp(14px,1.2vw,22px); font-weight:500; gap:.94vw; }
.mini-cover { width:clamp(34px,3.23vw,60px); aspect-ratio:1; overflow:hidden; border-radius:15%; flex:none }
.login-link,.empty-folders { color:#b5b3c6; font-size:clamp(12px,1vw,18px); padding:.9vw; gap:.55vw }
.logs { position:relative; margin:.72vw 0 1.05vw; }
.log-link { padding:.6vw 1.55vw; gap:.8vw; }
.log-link svg, .log-menu svg { width:1.25em; height:1.25em; }
.reveal { opacity:0; margin-left:auto; }
.log-link:hover .reveal { opacity:1 }
.log-menu { position:absolute; left:4%; bottom:108%; width:92%; z-index:30; border-radius:12px; padding:5px; background:#21212e; box-shadow:0 12px 36px #0007; border:1px solid #3a3949; }
.log-menu button { padding:10px 8px; gap:8px; font-size:.92em }
</style>
