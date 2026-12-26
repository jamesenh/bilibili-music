<script setup lang="ts">
/** 展示搜索历史、键盘快捷键和无边框窗口控制，桌面操作统一走桥接层。 */
import { ref, computed, onMounted, onUnmounted, watch } from 'vue'
import {
  Search,
  History,
  Keyboard,
  X,
  Minus,
  Square,
  Copy,
  ChevronLeft,
  ChevronRight,
  ChevronDown,
  Trash2,
} from 'lucide-vue-next'
import Artwork from './Artwork.vue'
import ShortcutDialog from './ShortcutDialog.vue'
import { usePlayerStore } from '@/stores/player'
import type { TrayPlatform } from '@/types/music'
import { isSearchShortcut } from '@/utils/playbackShortcuts'
import {
  apiWindowMinimize,
  apiWindowToggleMaximize,
  apiWindowClose,
  apiWindowIsMaximized,
} from '@/services/tauriBridge'

const props = defineProps<{
  /** 根据实际可用的系统入口提示留存方式，托盘初始化失败时仍直接关闭。 */
  trayPlatform: TrayPlatform
  query: string
  canBack: boolean
  canForward: boolean
  userName?: string
  userAvatar?: string
  searchHistory?: string[]
}>()

const emit = defineEmits<{
  /** 按住 Shift 关闭时直接请求退出，绕过窗口的后台留存。 */
  (e: 'exit'): void
  (e: 'search', query: string): void
  (e: 'travel', direction: -1 | 1): void
  (e: 'remove-history', keyword: string): void
  (e: 'clear-history'): void
  (e: 'open-account'): void
}>()

const player = usePlayerStore()
const searchQuery = ref(props.query)
const input = ref<HTMLInputElement>()
watch(() => props.query, query => { searchQuery.value = query })

/** 搜索框和帮助显示当前平台惯用的修饰键，实际两种组合都可使用。 */
const modifier = navigator.platform.startsWith('Mac') ? '⌘' : 'Ctrl'
/** 关闭后卸载对话框，避免隐藏的 dialog 继续拦截快捷键。 */
const shortcutsOpen = ref(false)

/** 标题栏按钮和问号快捷键共享帮助入口，保留底层队列状态。 */
function openShortcuts(): void {
  shortcutsOpen.value = true
}

/** 在普通页面用 Ctrl 或 ⌘ 加 K 快速选中搜索词，模态框打开时保留其键盘焦点。 */
function focusSearch(event: KeyboardEvent): void {
  if (!isSearchShortcut(event)) return
  if (document.querySelector('[role="dialog"]')) return
  event.preventDefault()
  openSearch()
}

/** 空歌单的搜索入口与键盘快捷键复用同一个输入框，避免另建搜索页。 */
function openSearch(): void {
  player.isQueueOpen = false
  input.value?.focus()
  input.value?.select()
  isFocus.value = true
}
defineExpose({ openSearch, openShortcuts })
const isFocus = ref(false)

// 搜索历史联想（按包含匹配过滤，最多显示 8 条）
const filteredHistory = computed(() => {
  const list = props.searchHistory || []
  const q = searchQuery.value.trim().toLowerCase()
  if (!q) return list.slice(0, 8)
  return list.filter((item) => item.toLowerCase().includes(q)).slice(0, 8)
})

/** 提交非空关键词并通知上层发起搜索与持久化记录。 */
function submitSearch(term?: string) {
  const target = (term !== undefined ? term : searchQuery.value).trim()
  if (!target) return
  searchQuery.value = target
  isFocus.value = false
  input.value?.blur()
  emit('search', target)
}

/** 输入框失焦后延迟关闭下拉框，确保点击下拉项的 mousedown 能先执行。 */
function handleInputBlur() {
  window.setTimeout(() => {
    isFocus.value = false
  }, 120)
}

/** 阻止聚焦丢失并请求上层删除单条持久化搜索词。 */
function removeHistoryItem(e: Event, item: string) {
  e.preventDefault()
  e.stopPropagation()
  emit('remove-history', item)
}

/** 阻止聚焦丢失并请求上层清空全部持久化搜索历史。 */
function clearAllHistory(e: Event) {
  e.preventDefault()
  e.stopPropagation()
  emit('clear-history')
}

// 窗口控制与最大化监听
const isMaximized = ref(false)

/** 查询桌面窗口最大化状态以同步控制按钮。 */
async function checkMaximized() {
  isMaximized.value = await apiWindowIsMaximized()
}

/** 经桥接层请求最小化桌面窗口。 */
async function minimizeWindow() {
  await apiWindowMinimize()
}

/** 切换窗口最大化状态并刷新按钮。 */
async function toggleMaximizeWindow() {
  await apiWindowToggleMaximize()
  window.setTimeout(checkMaximized, 100)
}

/** 说明关闭后可从何处恢复主窗口，并提供无需查找托盘的退出方式。 */
const closeTitle = computed(() => {
  if (!props.trayPlatform) return '关闭'
  const location = props.trayPlatform === 'macos' ? '菜单栏' : '系统托盘'
  return `隐藏到${location}，按住 Shift 点击退出`
})

/** 常规关闭交给系统窗口事件，按住 Shift 则由主窗口保存位置并退出。 */
async function closeWindow(event: MouseEvent): Promise<void> {
  if (event.shiftKey) return emit('exit')
  await player.flushPreferences()
  await apiWindowClose().catch(() => { player.lastError = '无法关闭主窗口' })
}

/** 标题栏空白区域双击时切换最大化状态。 */
function handleHeaderDblClick(e: MouseEvent) {
  const target = e.target as HTMLElement | null
  if (target?.closest('input, button, .cursor-pointer')) return
  void toggleMaximizeWindow()
}

onMounted(async () => {
  window.addEventListener('keydown', focusSearch)
  await checkMaximized()
  window.addEventListener('resize', checkMaximized)
})

onUnmounted(() => {
  window.removeEventListener('keydown', focusSearch)
  window.removeEventListener('resize', checkMaximized)
})
</script>

<template>
  <header class="topbar" data-tauri-drag-region @dblclick="handleHeaderDblClick">
    <div class="travel">
      <button title="后退" class="icon-btn" :disabled="!canBack" @click="emit('travel', -1)"><ChevronLeft /></button>
      <button title="前进" class="icon-btn" :disabled="!canForward" @click="emit('travel', 1)"><ChevronRight /></button>
    </div>
    <div class="searchbox">
      <Search />
      <input ref="input" v-model="searchQuery" placeholder="搜索歌曲、歌手或合集" aria-label="搜索歌曲、歌手或合集"
        @focus="isFocus = true" @input="isFocus = true" @blur="handleInputBlur"
        @keydown.enter="!$event.isComposing && submitSearch()" @keydown.esc="input?.blur()" />
      <button v-if="searchQuery" class="icon-btn" title="清除搜索词" @mousedown.prevent @click="searchQuery = ''; input?.focus(); isFocus = true"><X /></button>
      <kbd v-else>{{ modifier }} K</kbd>

      <!-- 搜索历史下拉框 -->
      <div
        v-if="isFocus && filteredHistory.length > 0"
        class="absolute top-[calc(100%+8px)] left-0 right-0 bg-surface-panel/95 backdrop-blur-xl border border-surface-border rounded-xl shadow-modal overflow-hidden p-2 z-50 animate-in fade-in zoom-in-95 duration-150"
      >
        <div class="flex items-center justify-between px-2 py-1 text-[11px] text-neutral-400 font-medium">
          <span class="flex items-center gap-1">
            <History class="w-3 h-3 text-neutral-500" />
            搜索历史
          </span>
          <button
            class="hover:text-red-400 text-[10px] transition-colors flex items-center gap-0.5"
            @mousedown="clearAllHistory($event)"
          >
            <Trash2 class="w-2.5 h-2.5" />
            清空
          </button>
        </div>

        <div class="mt-1 flex flex-col gap-0.5">
          <div
            v-for="item in filteredHistory"
            :key="item"
            class="group flex items-center justify-between px-2.5 py-1.5 rounded-lg hover:bg-surface-hover text-xs text-neutral-300 hover:text-white cursor-pointer transition-colors"
            @mousedown.prevent="submitSearch(item)"
          >
            <span class="line-clamp-1">{{ item }}</span>
            <button
              class="opacity-0 group-hover:opacity-100 text-neutral-500 hover:text-neutral-300 p-0.5 rounded transition-all"
              @mousedown="removeHistoryItem($event, item)"
            >
              <X class="w-3 h-3" />
            </button>
          </div>
        </div>
      </div>
    </div>

    <div class="spacer" data-tauri-drag-region></div>
    <button class="icon-btn shortcuts" title="键盘快捷键（?）" aria-label="键盘快捷键"
      aria-haspopup="dialog" @click="openShortcuts"><Keyboard /></button>
    <button class="user" title="账号管理" @click="emit('open-account')">
      <span class="avatar">
        <img v-if="userAvatar" :src="userAvatar" alt="" referrerpolicy="no-referrer" />
        <Artwork v-else name="avatar" />
      </span>
      <span class="truncate">{{ userName || '未登录' }}</span>
      <ChevronDown />
    </button>
    <div class="window-actions">
      <button title="最小化" @click="minimizeWindow"><Minus /></button>
      <button :title="isMaximized ? '向下还原' : '最大化'" @click="toggleMaximizeWindow">
        <Copy v-if="isMaximized" /><Square v-else />
      </button>
      <button :title="closeTitle" @click="closeWindow"><X /></button>
    </div>
  </header>
  <ShortcutDialog v-if="shortcutsOpen" :modifier="modifier" :tray-platform="trayPlatform" @close="shortcutsOpen = false" />
</template>

<style scoped>
.topbar { grid-area:top; display:flex; align-items:center; min-width:0; padding:0 .55vw .46vw var(--gutter); position:relative; z-index:35 }
.travel,.window-actions,.user,.searchbox { display:flex; align-items:center; }
.travel { gap:.43vw; margin-right:1.43vw; }
.travel button:disabled { opacity:.7; }
.travel button { width:clamp(28px,2.45vw,46px); }
.spacer { height:100%; flex:1; min-width:2vw; }
/* 最小窗口下优先收缩搜索框，保留快捷键入口和右侧窗口控制的点击区域。 */
.shortcuts { flex:none; margin-right:1.2vw; color:#d5d4e1; }
.searchbox { position:relative; min-width:0; width:50%; max-width:800px; height:clamp(36px,3.03vw,56px); gap:.85vw; border:1px solid #3c3c4c; border-radius:clamp(9px,.91vw,16px); background:#20212d; padding:0 .84vw 0 1.1vw; }
.searchbox:focus-within { border-color:#9782ce }
.searchbox > svg { width:var(--icon); height:var(--icon); color:#ebeaf4; flex:none }
.searchbox input { flex:1; min-width:0; outline:none; font-size:clamp(14px,1.26vw,22px); background:transparent; user-select:text; }
.searchbox input::placeholder { color:#c7c6d1 }
kbd { color:#d5d4e1; font:400 clamp(10px,.91vw,17px)/1.4 'Segoe UI',sans-serif; border:1px solid #646476; padding:1px .36vw; border-radius:5px; background:#30303d; white-space:nowrap; }
.user { gap:.95vw; max-width:15vw; font-size:var(--label); font-weight:500; }
.user:hover { color:var(--accent) }
.user > svg { flex:none; width:1.05em; height:1.05em; }
.avatar { width:clamp(34px,3.1vw,58px); aspect-ratio:1; flex:none; border-radius:50%; overflow:hidden; border:1px solid #b2abc8; }
.avatar img { width:100%; height:100%; object-fit:cover }
.window-actions { margin-left:2.1vw; padding-left:1vw; position:relative; }
.window-actions::before { content:""; position:absolute; left:0; height:60%; border-left:1px solid #545466; }
.window-actions button { width:clamp(36px,3.95vw,72px); height:clamp(36px,3.2vw,60px); display:grid; place-items:center; border-radius:7px; }
.window-actions button:hover { background:#272735 }
.window-actions button:last-child:hover { background:#c83655 }
.window-actions svg { width:1.36em; height:1.36em; }
.window-actions button:nth-child(2) svg { width:1em; height:1em; }
</style>
