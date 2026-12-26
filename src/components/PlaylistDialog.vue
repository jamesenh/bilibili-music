<script setup lang="ts">
/** 本机歌单共用对话框，选择已有歌单可直接添加，新建和首批曲目一次提交。 */
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { ListMusic, Plus, X } from 'lucide-vue-next'
import type { PlaylistRequest } from '@/composables/usePlaylists'
import type { PlaylistSummary } from '@/types/music'

const props = defineProps<{
  /** 打开时选定的操作，关闭即卸载并丢弃输入。 */
  request: PlaylistRequest
  /** 本机可选的歌单。 */
  lists: PlaylistSummary[]
  /** 保存期间禁止关闭和重复提交。 */
  busy: boolean
  /** 后端或名称校验给出的中文错误。 */
  error: string
  /** 样式预览中提醒用户刷新后数据会丢失。 */
  preview: boolean
}>()
const emit = defineEmits<{
  /** 放弃本次操作。 */
  close: []
  /** 新建与改名传入名称，添加时可直接传入目标歌单。 */
  submit: [target: string | PlaylistSummary]
}>()

/** 使用原生对话框约束键盘焦点，关闭后焦点回到原入口。 */
const dialog = ref<HTMLDialogElement>()
/** 名称输入框用于进入编辑状态后自动选中名称。 */
const input = ref<HTMLInputElement>()
/** 重命名预填原名，其他操作不复用旧输入。 */
const name = ref(props.request.kind === 'rename' ? props.request.list.name : '')
/** 首次添加且没有歌单时直接显示创建表单。 */
const creating = ref(!props.lists.length)
/** 选择已有歌单时点击名称即可完成操作。 */
const choosing = computed(() => props.request.kind === 'add' && !creating.value)
/** 已选曲目只展示名称或总数，避免大型合集挤压可选歌单。 */
const selection = computed(() => {
  if (props.request.kind !== 'add') return ''
  const tracks = props.request.tracks
  return tracks.length === 1 ? tracks[0].pages[0].part || tracks[0].title : `已选择 ${tracks.length} 首曲目`
})
/** 在同一窗口切换目标选择和新建，不丢失待加入的分 P。 */
function startCreating(): void {
  creating.value = true
  void nextTick(() => input.value?.focus())
}

onMounted(() => {
  dialog.value?.showModal()
  input.value?.select()
})
onBeforeUnmount(() => dialog.value?.close())
</script>

<template>
  <dialog ref="dialog" role="dialog" aria-labelledby="playlist-heading" @cancel.prevent="emit('close')"
    @click.self="emit('close')" @keydown.esc.stop>
    <form @submit.prevent="!choosing && emit('submit', name)">
      <header>
        <h2 id="playlist-heading">{{ choosing ? '添加到歌单' : request.kind === 'delete' ? '删除歌单' :
          request.kind === 'rename' ? '重命名歌单' : '新建歌单' }}</h2>
        <button type="button" class="icon-btn" title="关闭" :disabled="busy" @click="emit('close')"><X /></button>
      </header>
      <p v-if="selection" class="truncate" :title="selection">{{ selection }}</p>
      <p v-if="preview" class="preview">浏览器预览中的歌单仅保留到页面刷新。</p>
      <template v-if="choosing">
        <button class="choice new" type="button" :disabled="busy" @click="startCreating"><Plus />新建歌单</button>
        <section aria-label="我的歌单">
          <button v-for="list in lists" :key="list.id" :disabled="busy" type="button" class="choice"
            @click="emit('submit', list)">
            <ListMusic /><span class="truncate" :title="list.name">{{ list.name }}</span><small>{{ list.trackCount }} 首</small>
          </button>
        </section>
      </template>
      <p v-else-if="request.kind === 'delete'" class="confirm">
        确定删除「{{ request.list.name }}」吗？歌单删除后无法恢复，已缓存的音频和当前播放队列会保留。
      </p>
      <input v-else ref="input" v-model="name" aria-label="歌单名称" placeholder="输入歌单名称" autocomplete="off" :disabled="busy" autofocus />
      <p v-if="error" role="alert">{{ error }}</p>
      <footer v-if="!choosing">
        <button v-if="request.kind === 'add' && lists.length" type="button" :disabled="busy" @click="creating = false">返回选择</button>
        <button v-else type="button" :disabled="busy" @click="emit('close')">取消</button>
        <button type="submit" :class="{ danger: request.kind === 'delete' }"
          :disabled="busy || (request.kind !== 'delete' && !name.trim())">
          {{ busy ? '处理中…' : request.kind === 'delete' ? '确认删除' : request.kind === 'rename' ? '保存' :
            request.kind === 'add' ? '创建并添加' : '创建' }}
        </button>
      </footer>
    </form>
  </dialog>
</template>

<style scoped>
/* 由原生模态层覆盖队列和播放器，长歌单只滚动目标区，保留创建和关闭入口。 */
dialog { margin:auto; width:clamp(380px,34vw,540px); padding:0; border-radius:18px; border:1px solid #3d3b50; background:#1b1b28; color:inherit; box-shadow:0 20px 90px #0009; }
dialog::backdrop { background:#05050bb3; backdrop-filter:blur(4px); }
form { padding:1.4em; display:grid; grid-template-columns:minmax(0,1fr); gap:1em; }
header,footer,.choice { display:flex; align-items:center; gap:.8em; }
header { justify-content:space-between; }
h2 { font-size:1.3em; font-weight:650; }
p,small { color:#bdb9cf; }
.preview { font-size:.9em; }
.confirm { overflow-wrap:anywhere; line-height:1.8; color:#dad7e9; }
input { color:white; user-select:text; background:#13131d; border:1px solid #48465c; border-radius:9px; padding:.78em .9em; }
input:focus { outline:1px solid var(--accent); }
section { max-height:44vh; overflow:auto; }
.choice { width:100%; border-radius:9px; padding:.8em; }
.choice svg { width:1.3em; height:1.3em; flex:none; color:var(--accent); }
.choice small { margin-left:auto; white-space:nowrap; }
.choice.new { color:var(--accent); background:#af8eff12; }
.choice:not(:disabled):hover,footer button:not(:disabled):hover { background:#343146; }
footer { justify-content:flex-end; }
footer button { padding:.5em 1.3em; border-radius:100px; }
footer button[type=submit] { background:var(--accent); color:#171327; font-weight:650; }
footer button.danger { background:#ff99ac; }
footer button[type=submit]:not(:disabled):hover { background:var(--accent); filter:brightness(1.1); }
footer button.danger:not(:disabled):hover { background:#ff99ac; }
[role=alert] { color:#ffadbc; }
</style>
