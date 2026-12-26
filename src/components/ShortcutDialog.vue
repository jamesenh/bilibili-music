<script setup lang="ts">
/** 展示主窗口快捷键，使用原生模态对话框管理焦点和恢复打开前的键盘位置。 */
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { Keyboard, X } from 'lucide-vue-next'
import type { TrayPlatform } from '@/types/music'

defineProps<{
  /** 与搜索框保持一致的当前平台修饰键名称。 */
  modifier: string
  /** 仅在实际存在系统图标时说明隐藏和彻底退出的区别。 */
  trayPlatform: TrayPlatform
}>()
const emit = defineEmits<{
  /** 点击遮罩、关闭按钮或按下 Esc 时请求标题栏卸载弹窗。 */
  close: []
}>()

/** 原生弹窗打开后禁止与底层界面交互，避免关闭帮助时同时收起队列。 */
const dialog = ref<HTMLDialogElement>()
onMounted(() => dialog.value?.showModal())
onBeforeUnmount(() => dialog.value?.close())
</script>

<template>
  <dialog ref="dialog" role="dialog" aria-labelledby="shortcuts-heading" aria-describedby="shortcuts-hint"
    @cancel.prevent="emit('close')" @keydown.esc.stop @click.self="emit('close')">
    <section>
      <header>
        <Keyboard aria-hidden="true" />
        <h2 id="shortcuts-heading">键盘快捷键</h2>
        <button autofocus class="icon-btn" aria-label="关闭快捷键帮助" title="关闭（Esc）" @click="emit('close')"><X /></button>
      </header>
      <dl>
        <div>
          <dt>播放 / 暂停</dt>
          <dd><kbd>空格</kbd> 或 <kbd>K</kbd></dd>
        </div>
        <div>
          <dt>上一首 / 下一首</dt>
          <dd><kbd>{{ modifier }}</kbd><kbd>←</kbd> / <kbd>{{ modifier }}</kbd><kbd>→</kbd></dd>
        </div>
        <div>
          <dt>快退 / 快进 5 秒</dt>
          <dd><kbd>←</kbd> / <kbd>→</kbd></dd>
        </div>
        <div>
          <dt>降低 / 提高音量 5%</dt>
          <dd><kbd>↓</kbd> / <kbd>↑</kbd></dd>
        </div>
        <div><dt>静音 / 取消静音</dt><dd><kbd>M</kbd></dd></div>
        <div><dt>切换随机播放</dt><dd><kbd>S</kbd></dd></div>
        <div><dt>切换循环模式</dt><dd><kbd>R</kbd></dd></div>
        <div class="search"><dt>搜索</dt><dd><kbd>{{ modifier }}</kbd><kbd>K</kbd></dd></div>
        <div><dt>查看快捷键</dt><dd><kbd>?</kbd></dd></div>
      </dl>
      <p id="shortcuts-hint">播放快捷键仅在主窗口生效，输入文字或打开弹窗时停用。</p>
      <p v-if="trayPlatform">
        关闭后可从{{ trayPlatform === 'macos' ? '右上角菜单栏' : '系统托盘' }}控制播放。按住 Shift 点击关闭可退出。
      </p>
    </section>
  </dialog>
</template>

<style scoped>
/* 延用歌单弹窗配色，限制高度以便小窗口或高缩放下仍可滚动查看全部键位。 */
dialog { margin:auto; width:clamp(420px,37vw,590px); max-height:90vh; overflow:auto; padding:0; border-radius:18px; border:1px solid #3d3b50; background:#1b1b28; color:inherit; box-shadow:0 20px 90px #0009; }
dialog::backdrop { background:#05050bb3; backdrop-filter:blur(4px); }
section { padding:1.4em 1.65em; }
header,dl div,dd { display:flex; align-items:center; }
header { gap:.75em; margin-bottom:1em; }
header > svg { color:var(--accent); width:1.65em; height:1.65em; }
h2 { font-size:1.3em; font-weight:650; margin-right:auto; }
dl div { justify-content:space-between; min-height:2.85em; }
dl .search { margin-top:.55em; border-top:1px solid #3d3b50; padding-top:.55em; }
dd { gap:.42em; color:#aca7c2; }
kbd { min-width:2em; padding:.16em .5em; border:1px solid #545267; border-bottom-width:2px; border-radius:6px; background:#2d2c40; color:#f4f1ff; text-align:center; font:550 1em/1.4 'Segoe UI',sans-serif; }
p { margin-top:1em; font-size:.93em; color:#bdb9cf; }
p + p { margin-top:.32em; }
</style>
