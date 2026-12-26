<script setup lang="ts">
/** 展示合集中已落盘的分P和字节数，任务操作统一交给上层处理。 */
import type { DownloadTask, TaskAction } from '@/types/music'
import { formatSize } from '@/utils/format'
import { Pause, Play, X, Download } from 'lucide-vue-next'

defineProps<{ tasks: DownloadTask[] }>()
const emit = defineEmits<{ control: [action: TaskAction, bvid?: string] }>()
const labels = { pending: '排队中', running: '缓存中', paused: '已暂停', failed: '缓存失败', done: '已完成' }
</script>

<template>
  <section v-if="tasks.length" class="rounded-xl border border-surface-border bg-surface-subtle text-[.96em]">
    <header class="flex items-center gap-3 p-3 border-b border-surface-border">
      <h2 class="flex gap-2 items-center mr-auto font-semibold text-neutral-200">
        <Download class="w-4 h-4 text-bili-hot" />下载任务 ({{ tasks.length }})
      </h2>
      <button class="hover:text-white" @click="emit('control', 'pauseAll')">全部暂停</button>
      <button class="hover:text-white" @click="emit('control', 'resumeAll')">全部继续</button>
      <button class="hover:text-white" @click="emit('control', 'clearDone')">清除已完成</button>
    </header>
    <div class="max-h-56 overflow-y-auto divide-y divide-surface-border">
      <div v-for="task in tasks" :key="task.bvid" class="flex items-center gap-3 px-3 py-2.5">
        <div class="min-w-0 flex-1">
          <p class="truncate text-neutral-200" :title="task.title">{{ task.title }}</p>
          <div class="flex items-center gap-2 text-[.9em] text-neutral-400 mt-1">
            <span :class="{ 'text-red-300': task.state === 'failed', 'text-emerald-300': task.state === 'done' }">
              {{ labels[task.state] }}{{ task.pageIndex ? ' · P' + task.pageIndex : '' }}
            </span>
            <span>{{ task.donePages }}/{{ task.totalPages || '…' }} P · {{ formatSize(task.bytesDone) }}</span>
            <progress class="flex-1 min-w-0 h-1 accent-bili-hot" :value="task.donePages" :max="task.totalPages || 1" />
          </div>
          <p v-if="task.error" class="text-red-300 mt-1">{{ task.error }}</p>
        </div>
        <button v-if="task.state === 'running' || task.state === 'pending'" title="暂停任务" class="p-1 hover:text-white" @click="emit('control', 'pause', task.bvid)">
          <Pause class="w-4 h-4" />
        </button>
        <button v-else-if="task.state !== 'done'" title="继续任务" class="p-1 hover:text-bili-hot" @click="emit('control', 'resume', task.bvid)">
          <Play class="w-4 h-4" />
        </button>
        <button title="移除任务，保留已缓存音频" class="p-1 hover:text-red-300" @click="emit('control', 'remove', task.bvid)">
          <X class="w-4 h-4" />
        </button>
      </div>
    </div>
  </section>
</template>

<style scoped>
progress { appearance:none; background:#3e3d4a; border-radius:6px; overflow:hidden; }
progress::-webkit-progress-bar { background:#3e3d4a; }
progress::-webkit-progress-value { background:var(--accent); }
header button { color:#bbb9c9; }
header button:hover { color:var(--accent); }
</style>
