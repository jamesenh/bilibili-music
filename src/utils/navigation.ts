/** 桌面内容区的访问记录，仅存页面标识和搜索词，不保留大列表或账号内容。 */
export interface LocationEntry {
  nav: string
  query: string
  intent?: 'play' | 'download'
}

/** 以发现页作为回退终点，登出时也重置到此状态。 */
export function home() {
  return { entries: [{ nav: 'discover', query: '' }] as LocationEntry[], index: 0 }
}

/** 前进后退后打开新页面时丢弃旧分支，重复访问当前页面只刷新内容。 */
export function visit(stack: ReturnType<typeof home>, entry: LocationEntry) {
  const current = stack.entries[stack.index]
  if (current.nav === entry.nav && current.query === entry.query && current.intent === entry.intent) return
  stack.entries.splice(stack.index + 1, Infinity, entry)
  stack.index++
}

/** 只允许在现有记录中移动，越界时保持当前位置。 */
export function travel(stack: ReturnType<typeof home>, step: -1 | 1): LocationEntry | undefined {
  const next = stack.entries[stack.index + step]
  if (next) stack.index += step
  return next
}
