/** 协调账号的只读收藏夹列表与本机显示偏好，编辑不会修改服务器数据。 */
import { computed, ref, shallowRef } from 'vue'
import {
  apiGetUserFavFolders, apiLoadHiddenFavFolders, apiSaveHiddenFavFolders, isTauri,
} from '@/services/tauriBridge'
import type { FavFolder } from '@/types/music'
import { mergeHiddenFavIds } from '@/utils/favFolders'

/** 将完整列表留给编辑器，侧栏和页面导航都只使用已经过本机设置筛选的列表。 */
export function useFavFolders() {
  /** 登录检测确认的账号编号，登出或过期后为空。 */
  let mid: number | undefined
  /** 同一账号重新登录也要丢弃旧会话的读写回执。 */
  let generation = 0
  /** 接口返回的完整列表，保留原始顺序和私密标记。 */
  const folders = shallowRef<FavFolder[]>([])
  /** 空值表示尚未读到设置，空集合才表示没有隐藏项。 */
  const hidden = shallowRef<Set<number> | null>(null)
  /** 列表和偏好均已加载后才显示，避免启动时短暂露出隐藏项。 */
  const visible = computed(() => {
    const ids = hidden.value
    return ids ? folders.value.filter(folder => !ids.has(folder.id)) : []
  })
  /** 加载期间禁止打开编辑器，以免替换正在编辑的列表。 */
  const loading = ref(false)
  /** 读配置或获取列表失败时，侧栏可直接重试。 */
  const loadError = ref('')
  /** 编辑器卸载即丢弃尚未保存的选择。 */
  const editing = ref(false)
  /** 保存期间保持弹窗打开，避免重复提交。 */
  const saving = ref(false)
  /** 失败时保留弹窗内的选择并允许重试。 */
  const saveError = ref('')

  /** 每次登录只读取一次偏好，手动刷新保留已保存的设置，新增收藏夹默认显示。 */
  async function refresh(): Promise<void> {
    if (!mid || loading.value || editing.value) return
    const current = generation
    loading.value = true
    loadError.value = ''
    try {
      if (!hidden.value) {
        const ids = await apiLoadHiddenFavFolders(mid)
        if (current !== generation) return
        hidden.value = new Set(ids)
      }
      const list = await apiGetUserFavFolders()
      if (current === generation) folders.value = list
    } catch {
      if (current === generation) {
        loadError.value = hidden.value ? '获取收藏夹失败' : '读取显示设置失败'
      }
    } finally {
      if (current === generation) loading.value = false
    }
  }

  /** 切换身份时同步清空旧列表和弹窗，未登录或浏览器预览不发起任何请求。 */
  async function setAccount(next?: number): Promise<void> {
    generation++
    mid = isTauri() ? next : undefined
    folders.value = []
    hidden.value = null
    editing.value = saving.value = loading.value = false
    loadError.value = saveError.value = ''
    if (mid) await refresh()
  }

  /** 即使当前可见数为零，也能从完整列表重新选择。 */
  function edit(): void {
    if (loading.value || !folders.value.length || editing.value) return
    editing.value = true
    saveError.value = ''
  }

  /** 写入过程中禁止取消，避免磁盘和侧栏显示不一致。 */
  function cancel(): void {
    if (!saving.value) editing.value = false
  }

  /** 仅在本机配置确认落盘后应用勾选结果，旧账号的回执不能关闭新弹窗。 */
  async function save(selected: ReadonlySet<number>): Promise<void> {
    if (!mid || !editing.value || saving.value || !hidden.value) return
    const current = generation
    const next = mergeHiddenFavIds(hidden.value, folders.value, selected)
    saving.value = true
    saveError.value = ''
    try {
      await apiSaveHiddenFavFolders(mid, [...next])
      if (current !== generation) return
      hidden.value = next
      editing.value = false
    } catch {
      if (current === generation) saveError.value = '保存显示设置失败，请检查本机配置文件后重试'
    } finally {
      if (current === generation) saving.value = false
    }
  }

  return { folders, visible, loading, loadError, editing, saving, saveError, setAccount, refresh, edit, cancel, save }
}
