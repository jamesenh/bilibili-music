<script setup lang="ts">
/** 固定侧栏保留本地曲库、只读收藏夹及日志操作，头像和收藏夹名称来自当前会话。 */
import { ref } from 'vue'
import { Compass, Download, Clock, RefreshCw, FolderClosed, Lock, ChevronRight, LogIn, FolderOpen, FileDown } from 'lucide-vue-next'
import type { FavFolder } from '@/types/music'
import Artwork from './Artwork.vue'

defineProps<{
  currentNav: string
  favFolders: FavFolder[]
  loggedIn: boolean
  cachedSizeStr: string
  activeTasks: number
}>()
const emit = defineEmits<{
  'change-nav': [nav: string]
  'refresh-favs': []
  'open-logs': []
  'export-logs': []
  'open-account': []
}>()
const logsOpen = ref(false)
/** 与原桌面导航标识保持一致，搜索结果属于发现页。 */
const links = [
  { id: 'discover', label: '音乐发现', icon: Compass },
  { id: 'history', label: '最近播放', icon: Clock },
  { id: 'cache', label: '本地缓存', icon: Download },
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
    <div class="fav-heading">
      <span>B 站收藏夹</span>
      <button class="icon-btn" title="刷新收藏夹" @click="loggedIn ? emit('refresh-favs') : emit('open-account')"><RefreshCw /></button>
    </div>
    <div class="folder-list">
      <button v-for="(folder, i) in favFolders" :key="folder.id" class="folder-link"
        :aria-current="currentNav === 'fav-' + folder.id ? 'page' : undefined"
        :title="folder.title + ' · ' + folder.mediaCount + ' 项'" @click="emit('change-nav', 'fav-' + folder.id)">
        <span class="mini-cover"><Artwork :name="covers[i % covers.length]" /></span>
        <span class="truncate">{{ folder.title || '未命名收藏夹' }}</span>
        <Lock v-if="folder.isPrivate" class="w-3 h-3 shrink-0" />
      </button>
      <button v-if="!loggedIn" class="folder-link login-link" @click="emit('open-account')">
        <LogIn class="w-4 h-4" />登录查看收藏夹
      </button>
      <p v-else-if="!favFolders.length" class="empty-folders">暂无收藏夹</p>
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
.folder-list { min-height:0; flex:1; overflow-y:auto; }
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
