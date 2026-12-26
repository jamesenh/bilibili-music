/** 管理桌面账号的检测、同步与退出，只保留可展示的资料，手动凭据不写入响应式状态。 */
import { computed, ref } from 'vue'
import {
  apiGetSessionPath, apiGetUserInfo, apiOpenBilibili,
  apiLogout, apiSaveCookie, isTauri,
} from '@/services/tauriBridge'
import type { AccountOperation, AccountStatus, UserInfo } from '@/types/music'

/** 已保存的账号每十五分钟复查一次，避免重复打开弹窗时持续请求官网。 */
export const ACCOUNT_CHECK_INTERVAL = 15 * 60 * 1000

/** 默认浏览器和客户端各自管理登录状态，只有用户提交 Cookie 才能改变客户端账号。 */
export function useAccount() {
  /** 只保存最近一次确认有效的资料，网络失败时仍可显示上次昵称和头像。 */
  const user = ref<UserInfo | null>(null)
  /** 账号状态与正在检测分开，检测过程中继续显示此前的资料。 */
  const status = ref<AccountStatus>('loggedOut')
  /** 上次检测完成的本地时间，尚未检测时为空。 */
  const checkedAt = ref('')
  /** 桌面会话文件路径，预览不访问文件系统。 */
  const sessionPath = ref('')
  /** 当前是否仍有有效的只读检测正在进行。 */
  const checking = ref(false)
  /** 登录和登出互斥，避免不同命令争用同一份会话。 */
  const operation = ref<AccountOperation>('idle')
  /** 当前操作的中文提示，关闭弹窗后清除。 */
  const errorMsg = ref('')
  /** 检测结果只能更新发起时的会话，登录和退出会使迟到的旧结果失效。 */
  let generation = 0
  /** 手动检测只对发起它的弹窗有效，关闭弹窗不影响全局的启动检测。 */
  let manualCheck = false
  /** 系统接受了打开网页的请求，仅用于提示下一步，不代表官网或客户端已登录。 */
  const browserOpened = ref(false)
  /** 关闭账号弹窗后忽略上一次启动回执，不影响用户自己的浏览器。 */
  let browserGeneration = 0

  /** 顶栏在过期和暂时不可用时给出不同提示，避免误导用户重新登录。 */
  const title = computed(() => {
    if (status.value === 'expired') return '登录已过期'
    if (status.value === 'unavailable') return '状态待确认'
    if (user.value) return user.value.uname || 'B 站用户'
    return checking.value ? '检测中…' : '未登录'
  })

  /** 路径与网络检测独立，即使接口长时间无响应也能查看文件位置。 */
  async function loadPath(): Promise<void> {
    if (!isTauri()) return
    try {
      sessionPath.value = await apiGetSessionPath()
    } catch {
      sessionPath.value = '无法读取会话文件路径'
    }
  }

  /** 使尚未返回的检测失效，避免会话变更后旧资料又出现在界面上。 */
  function invalidateCheck(): void {
    generation++
    checking.value = false
    manualCheck = false
  }

  /** 清除弹窗操作提示，并使关闭前发起的手动检测失效。 */
  function dismiss(): void {
    if (manualCheck) invalidateCheck()
    browserGeneration++
    browserOpened.value = false
    if (operation.value === 'opening') operation.value = 'idle'
    errorMsg.value = ''
  }

  /** 交给系统默认浏览器打开 B 站，不读取其会话，保留当前客户端资料和正在进行的状态检测。 */
  async function openBrowser(): Promise<void> {
    if (!isTauri() || operation.value !== 'idle') return
    const current = ++browserGeneration
    operation.value = 'opening'
    browserOpened.value = false
    errorMsg.value = ''
    try {
      await apiOpenBilibili()
      if (current === browserGeneration) browserOpened.value = true
    } catch (error) {
      if (current !== browserGeneration) return
      errorMsg.value = typeof error === 'string' ? error : '无法打开默认浏览器，请手动打开 B 站'
    } finally {
      if (current === browserGeneration) operation.value = 'idle'
    }
  }

  /** 检测当前账号，后台复查不清除用户在弹窗内看到的操作失败提示。 */
  async function check(manual = false): Promise<void> {
    if (!isTauri() || checking.value || operation.value !== 'idle') return
    const current = ++generation
    checking.value = true
    manualCheck = manual
    if (manual) errorMsg.value = ''
    try {
      const { hasSession, ...profile } = await apiGetUserInfo()
      if (current !== generation) return
      user.value = profile.isLogin ? profile : null
      status.value = profile.isLogin ? 'loggedIn' : hasSession ? 'expired' : 'loggedOut'
    } catch {
      // 断网、风控和返回格式异常均不能据此判定凭据过期。
      if (current === generation) status.value = 'unavailable'
    } finally {
      if (current === generation) {
        checking.value = false
        manualCheck = false
        checkedAt.value = new Date().toLocaleTimeString('zh-CN')
      }
    }
  }

  /** 复查有会话且未确认过期的账号，空会话和明确过期后停止后台请求。 */
  function recheck(): void {
    if (status.value === 'loggedIn' || status.value === 'unavailable') void check()
  }

  /** 发起登录或退出，只有成功写入或删除文件后才更新资料。仅手动导入使用用户提供的 Cookie。 */
  async function change(action: 'saving' | 'logout', raw?: string): Promise<boolean> {
    if (!isTauri() || operation.value !== 'idle') return false
    const interrupted = checking.value
    invalidateCheck()
    operation.value = action
    errorMsg.value = ''
    let success = false
    try {
      if (action === 'logout') {
        await apiLogout()
        user.value = null
        status.value = 'loggedOut'
      } else {
        user.value = await apiSaveCookie(raw ?? '')
        status.value = 'loggedIn'
      }
      checkedAt.value = new Date().toLocaleTimeString('zh-CN')
      success = true
      return true
    } catch (error) {
      // 只展示命令边界给出的固定中文提示，不输出异常对象或凭据。
      errorMsg.value = typeof error === 'string' ? error : '账号操作失败，请稍后重试'
      return false
    } finally {
      operation.value = 'idle'
      // 首次启动检测被导入或退出打断时，操作失败后仍需重新确认原会话。
      if (interrupted && !success) void check()
    }
  }

  return { user, status, title, checkedAt, sessionPath, checking, operation, errorMsg, browserOpened,
    loadPath, check, recheck, invalidateCheck, dismiss, change, openBrowser }
}
