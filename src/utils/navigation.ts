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

/** 同步清理前进和后退记录，当前页被移除时回到最近的有效页，首项发现页始终保留。 */
function retainPages(stack: ReturnType<typeof home>, keep: (entry: LocationEntry) => boolean): LocationEntry {
  const previous = stack.entries.slice(0, stack.index + 1).filter(keep)
  stack.entries = stack.entries.filter(keep)
  stack.index = previous.length - 1
  return stack.entries[stack.index]
}

/** 删除本地歌单后清理其全部访问记录，回到最近一个仍存在的页面并保留搜索意图。 */
export function forgetPlaylist(stack: ReturnType<typeof home>, id: number): LocationEntry {
  return retainPages(stack, entry => entry.nav !== 'playlist-' + id)
}

/** 清理已隐藏或已不在当前账号列表内的收藏夹，精确匹配编号以保留同名歌单和其他页面。 */
export function retainVisibleFavs(stack: ReturnType<typeof home>, visibleIds: number[]): LocationEntry {
  const allowed = new Set(visibleIds.map(id => 'fav-' + id))
  return retainPages(stack, entry => !entry.nav.startsWith('fav-') || allowed.has(entry.nav))
}
