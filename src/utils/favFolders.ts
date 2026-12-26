/** 按收藏夹编号匹配页面和合并本机显示设置，不依赖名称、公开状态或后端顺序。 */
import type { FavFolder } from '@/types/music'

/**
 * 从当前账号的侧栏列表中找出目标收藏夹，私密标记只用于展示，读取权限由 B 站按登录态校验。
 * @param visible 当前账号已经过本机显示设置筛选的列表，登出或切换账号时为空。
 * @param nav 侧栏或历史记录中的完整导航标识，隐藏、失效或非收藏夹页面返回 undefined。
 */
export function findVisibleFav(visible: readonly FavFolder[], nav: string): FavFolder | undefined {
  return visible.find(folder => nav === 'fav-' + folder.id)
}

/**
 * 只更新本次编辑器列出的收藏夹，暂时未返回的隐藏项下次出现时仍保持隐藏。
 * @param previous 当前账号已保存的隐藏编号。
 * @param folders 本次编辑时的完整列表，包括隐藏项。
 * @param selected 勾选后要在侧栏展示的编号，空集合表示全部隐藏。
 */
export function mergeHiddenFavIds(
  previous: ReadonlySet<number>,
  folders: readonly FavFolder[],
  selected: ReadonlySet<number>,
): Set<number> {
  const hidden = new Set(previous)
  for (const { id } of folders) {
    if (selected.has(id)) hidden.delete(id)
    else hidden.add(id)
  }
  return hidden
}
