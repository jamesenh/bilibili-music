/** 用可控的桌面命令响应验证真实账号组合逻辑与桥接参数，不连接官网或使用本机会话。 */
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { it } from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import type { AccountCheck, UserInfo } from '../src/types/music.ts'

registerHooks({
  /** 将应用别名指向源码，保留真实桥接层。 */
  resolve(id, context, next) {
    return next(id.startsWith('@/') ? new URL('../src/' + id.slice(2) + '.ts', import.meta.url).href : id, context)
  },
})
const { useAccount } = await import('../src/composables/useAccount.ts')

/** 原账号的公开资料，没有凭据字段。 */
const user: UserInfo = { isLogin: true, mid: 8, uname: '乐迷', avatar: '' }
/** 空会话和已过期会话使用相同的公开资料，通过 hasSession 区分。 */
const guest: AccountCheck = { hasSession: false, isLogin: false, mid: 0, uname: '', avatar: '' }

/** 仅模拟 IPC 回执，不把手动输入的内容留在调用记录里。 */
function desktop(invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown>): void {
  Object.assign(globalThis, { window: { __TAURI_INTERNALS__: { invoke } } })
}

it('无会话不轮询，断网保留已验证资料，明确失效后清除资料并停止复查', async () => {
  let checks = 0
  desktop(async cmd => {
    assert.equal(cmd, 'get_user_info')
    switch (++checks) {
      case 1: return guest
      case 2: return { hasSession: true, ...user }
      case 3: throw new Error('接口暂不可用')
      case 4: return { ...guest, hasSession: true }
      default: assert.fail('不应重复检测')
    }
  })
  const account = useAccount()
  await account.check()
  assert.equal(account.status.value, 'loggedOut')
  assert.ok(account.checkedAt.value)
  account.recheck()
  assert.equal(checks, 1)
  await account.check(true)
  assert.equal(account.status.value, 'loggedIn')
  account.recheck()
  await tick()
  assert.equal(account.status.value, 'unavailable')
  assert.deepEqual(account.user.value, user)
  account.recheck()
  await tick()
  assert.equal(account.status.value, 'expired')
  assert.equal(account.user.value, null)
  account.recheck()
  assert.equal(checks, 4)
})

it('启动默认浏览器不传任何参数，关闭弹窗允许重试，只有手动提交后才切换账号', async () => {
  let launches = 0
  const pending = Promise.withResolvers<void>()
  desktop(async (cmd, args) => {
    if (cmd === 'get_user_info') return { hasSession: true, ...user }
    if (cmd === 'save_cookie') return { ...user, mid: 12 }
    assert.equal(cmd, 'open_bilibili')
    assert.deepEqual(Object.keys(args ?? {}), [])
    if (++launches === 1) return pending.promise
  })
  const account = useAccount()
  await account.check()
  const first = account.openBrowser()
  assert.equal(account.operation.value, 'opening')
  await account.openBrowser()
  assert.equal(launches, 1)
  account.dismiss()
  assert.equal(account.operation.value, 'idle')
  await account.openBrowser()
  assert.equal(launches, 2)
  pending.reject('旧的打开请求失败')
  await first
  assert.equal(account.browserOpened.value, true)
  assert.equal(account.errorMsg.value, '')
  assert.deepEqual(account.user.value, user)
  assert.equal(account.operation.value, 'idle')
  assert.equal(await account.change('saving', String(process.pid)), true)
  assert.equal(account.user.value?.mid, 12)
})

it('浏览器打开回执不是登录成功，关闭弹窗后不恢复已过时的提示', async () => {
  const pending = Promise.withResolvers<void>()
  desktop(async cmd => {
    assert.equal(cmd, 'open_bilibili')
    return pending.promise
  })
  const account = useAccount()
  const first = account.openBrowser()
  account.dismiss()
  pending.resolve()
  await first
  assert.equal(account.browserOpened.value, false)
  await account.openBrowser()
  assert.equal(account.browserOpened.value, true)
  assert.equal(account.user.value, null)
  assert.equal(account.status.value, 'loggedOut')
  assert.equal(account.checkedAt.value, '')
})

it('启动检测、退出前检测的迟到结果不能覆盖新登录或恢复已退出账号', async () => {
  const first = Promise.withResolvers<AccountCheck>()
  const last = Promise.withResolvers<AccountCheck>()
  let checks = 0
  desktop(async cmd => {
    if (cmd === 'get_user_info') return ++checks === 1 ? first.promise : last.promise
    if (cmd === 'save_cookie') return user
    assert.equal(cmd, 'logout')
  })
  const account = useAccount()
  const startup = account.check()
  await account.check()
  assert.equal(checks, 1)
  assert.equal(await account.change('saving', String(process.pid)), true)
  first.resolve(guest)
  await startup
  assert.deepEqual(account.user.value, user)
  const earlier = account.check(true)
  assert.equal(await account.change('logout'), true)
  last.resolve({ hasSession: true, ...user })
  await earlier
  assert.equal(account.status.value, 'loggedOut')
  assert.equal(account.user.value, null)
  assert.equal(account.checking.value, false)
})

it('手动登录只提交对应字段，重新同步或删除失败保留原账号并提供提示', async () => {
  let saves = 0
  desktop(async (cmd, args) => {
    if (cmd === 'save_cookie') {
      assert.deepEqual(Object.keys(args), ['cookieStr'])
      if (++saves > 1) throw '登录已超时'
      return user
    }
    if (cmd === 'open_bilibili') throw '无法启动默认浏览器'
    if (cmd === 'logout') throw '无法删除本地会话'
    assert.fail('不应执行附加命令')
  })
  const account = useAccount()
  assert.equal(await account.change('saving', String(process.pid)), true)
  await account.openBrowser()
  assert.equal(account.browserOpened.value, false)
  assert.equal(account.errorMsg.value, '无法启动默认浏览器')
  assert.equal(await account.change('saving', String(process.pid)), false)
  assert.equal(account.errorMsg.value, '登录已超时')
  assert.equal(await account.change('logout'), false)
  assert.equal(account.errorMsg.value, '无法删除本地会话')
  assert.equal(account.status.value, 'loggedIn')
  assert.deepEqual(account.user.value, user)
})

it('关闭弹窗忽略手动检测回执，后台的启动检测仍可更新账号', async () => {
  let checks = 0
  desktop(async () => ++checks === 1 ? { hasSession: true, ...user } : guest)
  const account = useAccount()
  const startup = account.check()
  account.dismiss()
  await startup
  assert.equal(account.status.value, 'loggedIn')
  const manual = account.check(true)
  account.dismiss()
  await manual
  assert.deepEqual(account.user.value, user)
  assert.equal(account.checking.value, false)
})

it('浏览器预览不登录、不读取本地路径、不展示虚构账号', async () => {
  Object.assign(globalThis, { window: {} })
  const account = useAccount()
  await account.loadPath()
  await account.check()
  await account.openBrowser()
  assert.equal(account.browserOpened.value, false)
  assert.equal(account.errorMsg.value, '')
  assert.equal(await account.change('saving'), false)
  assert.equal(account.user.value, null)
  assert.equal(account.sessionPath.value, '')
  assert.equal(account.checkedAt.value, '')
})
