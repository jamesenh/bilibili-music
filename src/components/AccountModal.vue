<script setup lang="ts">
/** 引导用户在默认浏览器登录并手动导入 Cookie，账号校验和会话变更交给上层处理。 */
import { computed, ref, watch } from 'vue'
import {
  AlertCircle, ChevronDown, Globe, KeyRound, Loader2, LogOut, RefreshCw,
  ShieldAlert, UserRound, X,
} from 'lucide-vue-next'
import type { AccountOperation, AccountStatus, UserInfo } from '@/types/music'

/** 弹窗只接收可公开展示的账号资料与当前操作状态。 */
const props = defineProps<{
  /** 是否展示账号弹窗。 */
  isOpen: boolean
  /** 最近一次校验的公开资料，未登录或尚未取得资料时为空。 */
  userInfo: UserInfo | null
  /** 桌面端提供的会话文件绝对路径，读取前为空串。 */
  sessionPath: string
  /** 上一次检测得到的会话状态。 */
  status: AccountStatus
  /** 正在只读检测账号时仅禁用重复检测。 */
  checking: boolean
  /** 正在进行的浏览器启动或会话变更操作。 */
  operation: AccountOperation
  /** 系统已接收打开请求，不代表浏览器已成功加载或用户已登录。 */
  browserOpened: boolean
  /** 上层提供的安全错误提示，无错误时为空串。 */
  errorMsg: string
  /** 最近一次检测的本地时间文本，未检测时为空串。 */
  checkedAt: string
  /** 非桌面预览禁止发起登录或输入凭据。 */
  desktop: boolean
}>()

/** 将用户主动发起的账号操作交给上层处理。 */
const emit = defineEmits<{
  /** 关闭弹窗，不影响外部浏览器。 */
  close: []
  /** 请求系统默认浏览器打开 B 站。 */
  browser: []
  /** 手动重新验证本地登录状态。 */
  check: []
  /** 提交用户主动粘贴的非空 Cookie 文本。 */
  save: [cookie: string]
  /** 退出账号并删除本地会话。 */
  logout: []
}>()

/** 使用原生模态框限制键盘焦点，避免输入凭据时误操作背景页面。 */
const dialog = ref<HTMLDialogElement>()
/** 已登录时按需展开切换账号，其他状态直接允许粘贴。 */
const switching = ref(false)
/** 凭据只在提交时从密码框读取，避免写入响应式状态。 */
const cookieInput = ref<HTMLInputElement>()
/** 只记录是否有非空输入，用于控制提交按钮。 */
const hasInput = ref(false)
/** 保存或登出完成前保持弹窗，以便展示失败原因。 */
const canClose = computed(() => props.operation === 'idle' || props.operation === 'opening')

/** 网络或接口异常无法确认登录状态，保留原资料并允许重新检测或退出。 */
const statusText: Record<AccountStatus, string> = {
  /** 本地无登录会话。 */
  loggedOut: '未登录',
  /** 官网已确认会话有效。 */
  loggedIn: '已登录',
  /** 官网明确返回未登录。 */
  expired: '登录已过期，请重新登录',
  /** 暂时无法取得有效检测结果。 */
  unavailable: '暂时无法确认登录状态',
}

watch(dialog, (element) => {
  if (element) element.showModal()
  else switching.value = false
})

// 系统调用只表示发出了打开请求，焦点留给手动输入，不读取浏览器或剪贴板。
watch(() => props.browserOpened, (opened) => {
  if (opened) cookieInput.value?.focus()
}, { flush: 'post' })

watch(cookieInput, (input) => {
  // 收起切换账号或关闭弹窗会移除密码框，下一次展开不能沿用旧的输入状态。
  hasInput.value = false
  if (switching.value) input?.focus()
})

/** 点击遮罩和关闭按钮都遵循同一操作限制，Esc 由主窗口统一处理。 */
function requestClose(): void {
  if (canClose.value) emit('close')
}

/** 手动提交后立即清空密码框，校验失败也不保留原凭据。 */
function submitCookie(): void {
  const input = cookieInput.value
  if (!input || !props.desktop || props.operation !== 'idle') return
  const raw = input.value.trim()
  if (!raw) return
  input.value = ''
  hasInput.value = false
  emit('save', raw)
}
</script>

<template>
  <dialog
    v-if="isOpen" ref="dialog" role="dialog" aria-modal="true" aria-labelledby="account-title"
    class="m-auto w-full max-w-md rounded-2xl bg-surface-panel text-neutral-200 border border-surface-border shadow-modal backdrop:bg-black/60 backdrop:backdrop-blur-sm"
    @cancel.prevent
    @click.self="requestClose"
  >
    <div class="space-y-4 p-5 text-xs">
      <header class="flex items-center justify-between">
        <h2 id="account-title" class="text-base font-semibold text-white">B 站账号</h2>
        <button class="icon-btn" aria-label="关闭账号弹窗" :disabled="!canClose" @click="requestClose">
          <X />
        </button>
      </header>

      <div class="flex items-center gap-3">
        <div class="grid place-items-center w-11 h-11 rounded-full bg-bili-hot/10 text-bili-hot overflow-hidden shrink-0">
          <img v-if="userInfo?.avatar" :src="userInfo.avatar" alt="" referrerpolicy="no-referrer" class="w-full h-full object-cover" />
          <UserRound v-else class="w-5 h-5" />
        </div>
        <div class="flex-1 min-w-0 space-y-1" role="status">
          <div v-if="userInfo?.mid" class="flex items-center gap-2">
            <span class="truncate font-semibold text-white">{{ userInfo.uname || 'B 站用户' }}</span>
            <span class="shrink-0 text-[11px] text-neutral-400">MID {{ userInfo.mid }}</span>
          </div>
          <p v-if="!desktop">请在桌面客户端中登录和检测账号。</p>
          <p v-else-if="checking" class="text-bili-hot">正在检测账号状态…</p>
          <p v-else :class="{
            'text-emerald-400': status === 'loggedIn',
            'text-amber-300': status === 'expired' || status === 'unavailable',
          }">{{ statusText[status] }}</p>
          <p v-if="desktop && checkedAt" class="text-[11px] text-neutral-400">上次检测 {{ checkedAt }}</p>
        </div>
        <button
          v-if="desktop" class="flex items-center gap-1.5 text-bili-hot hover:text-white transition-colors"
          :disabled="checking || operation !== 'idle'" @click="emit('check')"
        >
          <RefreshCw class="w-3.5 h-3.5" :class="{ 'animate-spin': checking }" />
          检测账号状态
        </button>
      </div>

      <div v-if="errorMsg" role="alert" class="flex items-start gap-2 p-3 rounded-xl bg-red-400/10 text-red-300 leading-relaxed">
        <AlertCircle class="w-4 h-4 mt-0.5 shrink-0" />
        <span>{{ errorMsg }}</span>
      </div>

      <button
        v-if="desktop && status === 'loggedIn'"
        class="flex items-center gap-1.5 text-neutral-300 hover:text-white"
        :disabled="operation !== 'idle'" :aria-expanded="switching" @click="switching = !switching"
      >
        <KeyRound class="w-3.5 h-3.5" />
        切换账号
        <ChevronDown class="w-3.5 h-3.5 transition-transform" :class="{ 'rotate-180': switching }" />
      </button>

      <div v-if="desktop && operation !== 'logout' && (status !== 'loggedIn' || switching)" class="space-y-3 border-t border-surface-border pt-4">
        <div class="flex items-center justify-between gap-3">
          <h3 class="font-semibold text-white">
            <span class="mr-2 text-bili-hot">1</span>在系统默认浏览器登录
          </h3>
          <button
            class="flex items-center gap-1.5 py-2 px-3 rounded-lg bg-surface-hover text-bili-hot hover:text-white"
            :disabled="operation !== 'idle'" @click="emit('browser')"
          >
            <Loader2 v-if="operation === 'opening'" class="w-4 h-4 animate-spin" />
            <Globe v-else class="w-4 h-4" />
            {{ operation === 'opening' ? '正在打开…' : '打开 B 站' }}
          </button>
        </div>
        <p role="status" class="text-neutral-400 leading-relaxed">
          <span v-if="browserOpened">已请求打开 B 站。请在网页上登录，再回到这里粘贴 Cookie。</span>
          <span v-else>已在 B 站登录可直接粘贴 Cookie。</span>
          浏览器不会自动传递登录状态。
        </p>
        <label for="account-cookie" class="block font-semibold text-white">
          <span class="mr-2 text-bili-hot">2</span>手动导入 Cookie
        </label>
        <div class="flex gap-2">
          <input
            id="account-cookie" ref="cookieInput" type="password" autocomplete="off" :spellcheck="false"
            aria-label="B 站 Cookie" placeholder="粘贴包含 SESSDATA 的 Cookie"
            class="flex-1 min-w-0 rounded-lg px-3 py-2 bg-surface-subtle border border-surface-border focus:border-bili-hot outline-none"
            :disabled="operation !== 'idle'"
            @input="hasInput = !!cookieInput?.value.trim()" @keydown.enter.prevent="submitCookie"
          />
          <button
            class="flex items-center gap-1.5 px-3 rounded-lg bg-bili-hot hover:bg-bili-hot/90 text-[#161323] font-semibold"
            :disabled="!hasInput || operation !== 'idle'" @click="submitCookie"
          >
            <Loader2 v-if="operation === 'saving'" class="w-4 h-4 animate-spin" />
            {{ operation === 'saving' ? '正在验证' : '保存并登录' }}
          </button>
        </div>
      </div>

      <footer v-if="desktop" class="border-t border-surface-border pt-3 space-y-3">
        <div class="flex items-start gap-2 text-[12px] leading-relaxed text-neutral-400">
          <ShieldAlert class="w-4 h-4 mt-0.5 text-amber-300 shrink-0" />
          <div>
            Cookie 只发给 B 站，用于校验身份和访问接口。会话以明文 JSON 保存在本机，退出登录时删除。请勿分享 Cookie 或会话文件。
            <code class="block mt-1 break-all text-[11px] text-neutral-300">{{ sessionPath || '正在读取会话文件路径…' }}</code>
          </div>
        </div>
        <button
          v-if="status !== 'loggedOut'" class="flex items-center gap-1.5 text-red-300 hover:text-red-200"
          :disabled="operation !== 'idle'" @click="emit('logout')"
        >
          <Loader2 v-if="operation === 'logout'" class="w-3.5 h-3.5 animate-spin" />
          <LogOut v-else class="w-3.5 h-3.5" />
          {{ operation === 'logout' ? '正在退出…' : '退出登录' }}
        </button>
      </footer>
    </div>
  </dialog>
</template>

<style scoped>
/* WebView2 默认提供显示密码的眼睛按钮，避免用户误点后暴露完整凭据。 */
input[type=password]::-ms-reveal { display:none; }
</style>
