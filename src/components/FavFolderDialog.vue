<script setup lang="ts">
/** 编辑当前账号的本机侧栏，勾选仅表示显示，不改变 B 站的内容和公开状态。 */
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { Lock, X } from 'lucide-vue-next'
import type { FavFolder } from '@/types/music'

const props = defineProps<{
  /** 只读接口返回的完整列表，包含之前隐藏的收藏夹。 */
  folders: FavFolder[]
  /** 打开时已经显示的收藏夹，用于初始化草稿。 */
  visible: FavFolder[]
  /** 写入期间锁定选择和关闭入口。 */
  saving: boolean
  /** 保存失败时在操作区上方显示原因。 */
  error: string
}>()
const emit = defineEmits<{
  /** 取消后卸载组件，丢弃本次勾选。 */
  close: []
  /** 提交希望显示的编号，允许一个都不选。 */
  save: [selected: ReadonlySet<number>]
}>()

/** 原生模态框限制键盘焦点，关闭后将焦点还给侧栏。 */
const dialog = ref<HTMLDialogElement>()
/** 独立的勾选草稿，按编号区分同名收藏夹，未保存前不影响侧栏。 */
const selected = ref(new Set(props.visible.map(folder => folder.id)))

/** 批量操作仅影响此次列出的项目，不修改接口返回的列表。 */
function selectAll(show: boolean): void {
  selected.value = new Set(show ? props.folders.map(folder => folder.id) : [])
}

onMounted(() => dialog.value?.showModal())
onBeforeUnmount(() => dialog.value?.close())
</script>

<template>
  <dialog ref="dialog" role="dialog" aria-labelledby="fav-heading" aria-describedby="fav-hint"
    @cancel.prevent="emit('close')" @keydown.esc.stop @click.self="emit('close')">
    <form @submit.prevent="emit('save', selected)">
      <header>
        <h2 id="fav-heading">编辑收藏夹显示</h2>
        <button type="button" class="icon-btn" title="关闭" :disabled="saving" @click="emit('close')"><X /></button>
      </header>
      <p id="fav-hint">勾选要在侧栏显示的收藏夹。设置仅对本机当前账号生效，不会修改 B 站收藏夹。</p>
      <div class="selection">
        <span aria-live="polite">已选 {{ selected.size }} / {{ folders.length }}</span>
        <button type="button" :disabled="saving || selected.size === folders.length" @click="selectAll(true)">全选</button>
        <button type="button" :disabled="saving || !selected.size" @click="selectAll(false)">全不选</button>
      </div>
      <section aria-label="B 站收藏夹">
        <label v-for="folder in folders" :key="folder.id" :title="folder.title || '未命名收藏夹'">
          <input v-model="selected" type="checkbox" :value="folder.id" :disabled="saving" />
          <span class="truncate">{{ folder.title || '未命名收藏夹' }}</span>
          <Lock v-if="folder.isPrivate" aria-label="私密收藏夹" />
          <small>{{ folder.mediaCount }} 项</small>
        </label>
      </section>
      <p v-if="error" role="alert">{{ error }}</p>
      <footer>
        <button type="button" :disabled="saving" @click="emit('close')">取消</button>
        <button type="submit" :disabled="saving">{{ saving ? '保存中…' : '保存' }}</button>
      </footer>
    </form>
  </dialog>
</template>

<style scoped>
/* 只滚动收藏夹列表，最小窗口和长名单下仍能看到批量选择与保存按钮。 */
dialog { margin:auto; width:clamp(420px,39vw,600px); padding:0; border-radius:18px; border:1px solid #3d3b50; background:#1b1b28; color:inherit; box-shadow:0 20px 90px #0009; }
dialog::backdrop { background:#05050bb3; backdrop-filter:blur(4px); }
form { display:flex; flex-direction:column; max-height:88vh; padding:1.45em; gap:.75em; }
header,.selection,label,footer { display:flex; align-items:center; gap:.75em; }
header { justify-content:space-between; }
h2 { font-size:1.3em; font-weight:650; }
p,small,.selection { color:#bdb9cf; line-height:1.65; }
.selection { font-size:.94em; font-variant-numeric:tabular-nums; }
.selection span { margin-right:auto; }
.selection button { color:var(--accent); padding:.25em .35em; border-radius:6px; }
section { overflow-y:auto; max-height:45vh; background:#14141f; padding:.3em; border:1px solid #343346; border-radius:12px; }
label { padding:.78em; cursor:pointer; border-radius:8px; }
label:hover,label:focus-within,.selection button:not(:disabled):hover,footer button:not(:disabled):hover { background:#2d2b40; }
input { flex:none; width:1.25em; height:1.25em; accent-color:var(--accent); cursor:pointer; }
input:focus-visible { outline:2px solid var(--accent); outline-offset:2px; }
label svg { width:1em; height:1em; color:#aaa4bb; flex:none; }
small { margin-left:auto; white-space:nowrap; font-variant-numeric:tabular-nums; font-size:.9em; }
footer { justify-content:flex-end; padding-top:.4em; }
footer button { padding:.55em 1.6em; border-radius:100px; }
footer button[type=submit] { color:#171327; font-weight:650; background:var(--accent); }
footer button[type=submit]:not(:disabled):hover { background:#caafff; }
[role=alert] { color:#ffadbc; }
</style>
