<script setup lang="ts">
/** 在底栏提供定时暂停选项，面板仅展示倒计时，实际暂停由播放器独立执行。 */
import { computed, ref, watch } from 'vue'
import { Check, Timer, X } from 'lucide-vue-next'
import { usePlayerStore } from '@/stores/player'
import { formatDuration } from '@/utils/format'

/** 分钟选项与播放仓库接受的时长一致。 */
const MINUTES = [15, 30, 60] as const
/** 当前播放和定时状态来自同一仓库，切歌或清空后无需维护副本。 */
const player = usePlayerStore()
/** 触发按钮与面板共同组成点击和键盘焦点的有效范围。 */
const root = ref<HTMLElement>()
/** 选择或按 Esc 关闭时还原到入口，便于继续操作底栏。 */
const trigger = ref<HTMLButtonElement>()
/** 打开时将键盘焦点移入面板，防止 Esc 传给底层页面。 */
const panel = ref<HTMLElement>()
/** 控制面板的挂载和外部事件监听。 */
const open = ref(false)
/** 仅面板可见时刷新当前毫秒时间，避免后台空转。 */
const now = ref(Date.now())
/** 以绝对到期时间计算剩余秒数，避免后台节流期间逐秒累积误差。 */
const remaining = computed(() => typeof player.sleepTimer === 'number'
  ? formatDuration(Math.ceil((player.sleepTimer - now.value) / 1000)) : '')

/** 打开面板时收起会盖住底栏上方内容的队列抽屉。 */
function toggle(): void {
  player.isQueueOpen = false
  open.value = !open.value
}

/** 主动关闭后恢复键盘焦点，点击外部则保留用户新选中的目标。 */
function close(): void {
  open.value = false
  trigger.value?.focus()
}

/** 设置本首结束或按分钟暂停，传入空值取消已设定的计时。 */
function select(option: 'track' | typeof MINUTES[number] | null): void {
  player.setSleepTimer(option)
  close()
}

/** 点击外部或将键盘焦点移出时关闭面板，反向 Tab 回到入口也可收起。 */
function dismissOutside(event: PointerEvent | FocusEvent): void {
  const keyboard = event.type === 'focusout'
  const next = keyboard ? event.relatedTarget : event.target
  const boundary = keyboard ? panel.value : root.value
  if (!(next instanceof Node) || !boundary?.contains(next)) open.value = false
}

// 监听与面板同寿命，先挂载再聚焦，外部点击不拦截目标控件的默认操作。
watch(open, (visible, _, cleanup) => {
  if (!visible) return
  panel.value?.focus()
  document.addEventListener('pointerdown', dismissOutside, true)
  cleanup(() => document.removeEventListener('pointerdown', dismissOutside, true))
}, { flush: 'post' })

// 本首播完依据媒体结束事件，无需墙钟或额外的进度监听。
watch([open, () => player.sleepTimer], ([visible, timer], _, cleanup) => {
  if (!visible || typeof timer !== 'number') return
  now.value = Date.now()
  const interval = window.setInterval(() => { now.value = Date.now() }, 1000)
  cleanup(() => window.clearInterval(interval))
})
</script>

<template>
  <!-- 防止 WebKit 点击按钮时先移走焦点，导致面板在 click 前被卸载。 -->
  <div ref="root" class="timer" @mousedown.prevent>
    <button ref="trigger" class="icon-btn" title="定时暂停" aria-label="定时暂停" aria-haspopup="dialog"
      :aria-expanded="open" :aria-pressed="player.sleepTimer !== null" @click="toggle">
      <Timer />
    </button>
    <section v-if="open" ref="panel" class="options" role="dialog" aria-labelledby="timer-heading"
      tabindex="-1" @focusout="dismissOutside" @keydown.esc.stop.prevent="close">
      <header>
        <h2 id="timer-heading">定时暂停</h2>
        <span v-if="remaining" role="timer">剩余 {{ remaining }}</span>
        <button class="icon-btn" aria-label="关闭定时暂停面板" @click="close"><X /></button>
      </header>
      <button class="track" :disabled="!player.currentPage || player.isResolving"
        :aria-pressed="player.sleepTimer === 'track'" @click="select('track')">
        本首播完 <Check v-if="player.sleepTimer === 'track'" />
      </button>
      <div class="minutes">
        <button v-for="minutes in MINUTES" :key="minutes" @click="select(minutes)">{{ minutes }} 分钟</button>
      </div>
      <button v-if="player.sleepTimer !== null" class="cancel" @click="select(null)">取消定时暂停</button>
    </section>
  </div>
</template>

<style scoped>
/* 面板锚定于图标右侧，倒计时和选项不占用底栏的滑轨宽度。 */
.timer { flex:none; position:relative; }
.timer > button[aria-pressed=true], .timer > button[aria-expanded=true] { color:var(--accent); background:#b99afa17; }
.timer > button[aria-pressed=true]::after { content:""; position:absolute; top:2px; right:2px; width:.45em; height:.45em; border-radius:50%; background:var(--accent); box-shadow:0 0 0 2px #211e2d; }
.options { position:absolute; right:-.7em; bottom:calc(100% + .9em); width:18em; padding:1em; display:grid; gap:.65em; background:#21212e; border:1px solid #464458; border-radius:14px; box-shadow:0 12px 36px #0008; outline:none; }
header,.track { display:flex; align-items:center; justify-content:space-between; }
h2 { font-size:1.1em; font-weight:650; }
[role=timer] { color:var(--accent); font-variant-numeric:tabular-nums; font-size:.94em; }
header button svg,.track svg { width:1.15em; height:1.15em; }
.track,.minutes button,.cancel { padding:.64em .24em; border-radius:8px; }
.track { padding-inline:.85em; }
.minutes { display:grid; grid-template-columns:repeat(3,1fr); gap:.45em; }
.track,.minutes button { background:#303041; }
.track[aria-pressed=true],.options button:not(:disabled):hover { background:#b99afa21; color:var(--accent); }
.cancel { color:#d4c8ee; }
</style>
