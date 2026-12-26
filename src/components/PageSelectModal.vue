<script setup lang="ts">
/** 点播时选择单个分 P，添加到本地歌单时可跨筛选结果多选。 */
import { ref, computed, watch } from 'vue'
import { X, Search, Layers, Play, Loader2, ListPlus } from 'lucide-vue-next'
import type { Video, Page } from '@/types/music'
import { formatDuration } from '@/utils/format'
import { usePlayerStore } from '@/stores/player'

const props = defineProps<{
  video: Video | null
  isOpen: boolean
  loading?: boolean
  /** 歌单选曲时点击行只切换勾选状态，不触发播放。 */
  adding?: boolean
}>()

const emit = defineEmits<{
  (e: 'close'): void
  (e: 'select-page', pageIndex: number): void
  /** 传出勾选的真实 cid，保留筛选前的分 P 身份。 */
  (e: 'add-pages', cids: ReadonlySet<number>): void
}>()

const player = usePlayerStore()
const filterText = ref('')
/** 用 cid 记录选择，搜索过滤后仍能选到正确的曲目。 */
const selected = ref(new Set<number>())

watch(
  () => props.isOpen,
  (open) => {
    if (open) {
      filterText.value = ''
      selected.value.clear()
    }
  }
)

const filteredPages = computed(() => {
  if (!props.video) return []
  const q = filterText.value.trim().toLowerCase()
  if (!q) return props.video.pages
  return props.video.pages.filter((p: Page) => p.part.toLowerCase().includes(q))
})

/** 只切换当前可见的结果，其他筛选条件下已经勾选的曲目保持原状。 */
const allVisible = computed(() => filteredPages.value.length > 0 && filteredPages.value.every(page => selected.value.has(page.cid)))

/** 预先确定操作方向，避免更新集合途中导致全选判断改变。 */
function toggleVisible(): void {
  const remove = allVisible.value
  for (const page of filteredPages.value) {
    if (remove) selected.value.delete(page.cid)
    else selected.value.add(page.cid)
  }
}

/** 根据当前视频与 cid 判断该分P是否正在播放。 */
function isCurrentActive(page: Page) {
  if (!props.video || player.currentVideo?.bvid !== props.video.bvid) return false
  return player.currentPage?.cid === page.cid
}

/** 歌单模式使用 cid 多选，点播模式将 cid 还原成原始零起始下标。 */
function select(page: Page): void {
  if (!props.video) return
  if (props.adding) {
    if (selected.value.has(page.cid)) selected.value.delete(page.cid)
    else selected.value.add(page.cid)
    return
  }
  const originalIndex = props.video.pages.findIndex((p: Page) => p.cid === page.cid)
  if (originalIndex !== -1) {
    emit('select-page', originalIndex)
  }
}
</script>

<template>
  <div
    v-if="isOpen && video" role="dialog" aria-modal="true" aria-label="选择分P"
    class="fixed inset-0 bg-black/60 backdrop-blur-sm z-50 flex items-center justify-center p-4 animate-in fade-in duration-150 select-none"
    @click.self="emit('close')"
  >
    <div
      class="w-full max-w-lg bg-surface-panel border border-surface-border rounded-2xl shadow-modal overflow-hidden flex flex-col max-h-[80vh] animate-in zoom-in-95 duration-150"
    >
      <!-- 弹窗头部 -->
      <div class="p-4 border-b border-surface-border flex items-center justify-between">
        <div class="flex items-center gap-2 min-w-0 pr-4">
          <div class="w-8 h-8 rounded-lg bg-bili-hot/20 text-bili-hot flex items-center justify-center shrink-0">
            <Layers class="w-4 h-4" />
          </div>
          <div class="flex flex-col min-w-0">
            <span class="text-xs font-semibold text-white truncate">{{ video.title }}</span>
            <span class="text-[11px] text-neutral-400">
              {{ loading ? '正在加载分P列表...' : adding ? '选择要添加到歌单的曲目' : `共 ${video.pages.length} 个分P / 歌曲` }}
            </span>
          </div>
        </div>
        <button
          class="p-1 rounded-lg text-neutral-400 hover:text-white hover:bg-surface-hover transition-colors"
          @click="emit('close')"
        >
          <X class="w-4 h-4" />
        </button>
      </div>

      <!-- 分P快速过滤搜索框 -->
      <div class="px-4 py-2 border-b border-surface-border bg-surface-subtle/50">
        <div class="h-8 rounded-lg bg-surface-hover/80 border border-surface-border flex items-center px-2.5 gap-2">
          <Search class="w-3.5 h-3.5 text-neutral-500" />
          <input
            v-model="filterText"
            type="text"
            placeholder="过滤分P或曲名..."
            class="w-full bg-transparent text-xs text-neutral-200 placeholder-neutral-500 outline-none"
          />
        </div>
      </div>

      <!-- 分P列表 -->
      <div class="min-h-0 overflow-y-auto p-2 flex flex-col gap-1">
        <div v-if="loading" class="py-10 flex flex-col items-center justify-center gap-2 text-neutral-400 text-xs">
          <Loader2 class="w-5 h-5 animate-spin text-bili-hot" />
          <span>正在获取合集分P信息...</span>
        </div>
        <div
          v-else-if="filteredPages.length === 0"
          class="py-10 text-center text-xs text-neutral-500"
        >
          未找到匹配的分P
        </div>
        <div
          v-for="page in filteredPages"
          v-else
          :key="page.cid"
          class="group flex shrink-0 items-center justify-between px-3 py-2 rounded-xl text-xs transition-colors cursor-pointer"
          :class="(adding ? selected.has(page.cid) : isCurrentActive(page))
            ? 'bg-bili-hot/15 text-bili-hot font-semibold border border-bili-hot/30'
            : 'text-neutral-300 hover:bg-surface-hover hover:text-white'"
          @click="select(page)"
        >
          <div class="flex items-center gap-2.5 min-w-0 pr-3">
            <input v-if="adding" type="checkbox" :aria-label="'P' + page.page + ' ' + page.part" :checked="selected.has(page.cid)"
              class="accent-bili-hot" @click.stop @change="select(page)" />
            <span class="text-[11px] font-mono text-neutral-500 w-6 shrink-0">
              P{{ page.page }}
            </span>
            <span class="truncate">{{ page.part }}</span>
          </div>

          <div class="flex items-center gap-2 shrink-0">
            <span class="text-[11px] font-mono text-neutral-400" :class="{ 'group-hover:hidden': !adding }">
              {{ formatDuration(page.duration) }}
            </span>
            <button v-if="!adding" :title="'播放 ' + page.part"
              class="hidden group-hover:flex group-focus-within:flex w-5 h-5 rounded-full bg-bili-hot text-white items-center justify-center shadow"
            >
              <Play class="w-2.5 h-2.5 fill-current ml-0.5" />
            </button>
            <button v-if="!adding" title="添加到歌单" class="icon-btn" @click.stop="emit('add-pages', new Set([page.cid]))"><ListPlus /></button>
          </div>
        </div>
      </div>
      <div v-if="adding && !loading" class="flex items-center justify-between shrink-0 gap-2 px-5 py-3 border-t border-surface-border text-xs">
        <button :disabled="!filteredPages.length" class="text-neutral-300 hover:text-white" @click="toggleVisible">
          {{ allVisible ? '取消全选' : '全选' }}{{ filterText.trim() ? '筛选结果' : '' }}
        </button>
        <button class="rounded-full px-4 py-2 bg-bili-hot text-black font-semibold" :disabled="!selected.size" @click="emit('add-pages', selected)">
          添加到歌单（{{ selected.size }}）
        </button>
      </div>
    </div>
  </div>
</template>
