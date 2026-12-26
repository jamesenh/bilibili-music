/** 管理本机歌单的摘要、当前曲目和编辑请求，播放队列由播放器独立持有。 */
import { computed, ref, shallowRef } from 'vue'
import {
  apiAddPlaylistTracks, apiCreatePlaylist, apiDeletePlaylist, apiEditPlaylistTrack,
  apiGetPlaylistTracks, apiListPlaylists, apiRenamePlaylist,
} from '@/services/tauriBridge'
import type { PlaylistDirection, PlaylistSummary, Video } from '@/types/music'
import { playlistNameError } from '@/utils/playlists'

/** 弹窗只持有打开时选定的目标，切歌不会改变待添加的分 P。 */
export type PlaylistRequest =
  | {
      /** 从侧栏创建空歌单。 */
      kind: 'create'
    }
  | {
      /** 选择已有歌单或同时新建。 */
      kind: 'add'
      /** 每项只包含选中的一个分 P。 */
      tracks: Video[]
    }
  | {
      /** 编辑已有歌单。 */
      kind: 'rename' | 'delete'
      /** 打开时的歌单摘要。 */
      list: PlaylistSummary
    }

/**
 * 让侧栏和各个添加入口共用一份本地状态，所有写操作等待曲库确认后再展示。
 * @param notify 使用主窗口的短时提示，弹窗内的错误单独呈现。
 * @param created 从侧栏创建成功后打开新歌单。
 * @param deleted 删除成功后清理相关导航记录。
 */
export function usePlaylists(
  notify: (message: string, kind?: 'error') => void,
  created: (id: number) => void,
  deleted: (id: number) => void,
) {
  /** 侧栏按新建时间倒序展示，不随账号切换而清空。 */
  const lists = ref<PlaylistSummary[]>([])
  /** 读取失败时提供重试入口，避免把失败显示为没有歌单。 */
  const listError = ref(false)
  /** 当前页面的本机编号，切到其他栏目时置空。 */
  const currentId = ref<number | null>(null)
  /** 歌单名称和数量始终从侧栏同一份摘要取得。 */
  const current = computed(() => lists.value.find(list => list.id === currentId.value))
  /** 仅保存当前选中歌单的曲目。 */
  const tracks = shallowRef<Video[]>([])
  /** 首次进入歌单时显示加载提示。 */
  const loading = ref(false)
  /** 读取曲目失败时保留重试入口。 */
  const loadError = ref('')
  /** 写入期间禁止重复提交或交错移动同一曲目。 */
  const busy = ref(false)
  /** 当前弹窗的操作与目标，关闭后清空。 */
  const dialog = shallowRef<PlaylistRequest | null>(null)
  /** 写入失败保留原输入，允许修正名称或重试。 */
  const dialogError = ref('')
  /** 分开隔离全局列表与页面请求，避免启动响应覆盖新建歌单。 */
  let listGeneration = 0
  /** 每次进入或离开歌单都使旧页面的结果失效，包括来回进入同一歌单。 */
  let pageGeneration = 0

  /** 启动或用户主动重试时读取摘要。 */
  async function refresh(): Promise<void> {
    const generation = ++listGeneration
    try {
      const result = await apiListPlaylists()
      if (generation !== listGeneration) return
      lists.value = result
      listError.value = false
    } catch {
      if (generation === listGeneration) listError.value = true
    }
  }

  /** 切换歌单时不保留上一页内容，原页调整顺序时保留可见列表以免滚动位置跳动。 */
  async function open(id: number | null): Promise<void> {
    const generation = ++pageGeneration
    if (id !== currentId.value) tracks.value = []
    currentId.value = id
    loadError.value = ''
    loading.value = id !== null && !tracks.value.length
    if (id === null) return
    try {
      const result = await apiGetPlaylistTracks(id)
      if (generation !== pageGeneration) return
      tracks.value = result
      if (current.value) current.value.trackCount = result.length
    } catch {
      if (generation !== pageGeneration) return
      tracks.value = []
      loadError.value = '读取歌单失败，请重试'
    } finally {
      if (generation === pageGeneration) loading.value = false
    }
  }

  /** 打开指定操作，传入空值关闭。写入期间保持目标不变，避免误报成功。 */
  function show(request: PlaylistRequest | null): void {
    if (busy.value) return
    dialogError.value = ''
    dialog.value = request
  }

  /** 提交名称或目标歌单，只有显式新建空歌单才跳转，添加时留在来源页以便继续选歌。 */
  async function submit(target: string | PlaylistSummary): Promise<void> {
    const action = dialog.value
    if (!action || busy.value) return
    const generation = pageGeneration
    const name = typeof target === 'string' ? target.trim() : ''
    dialogError.value = ''
    if (action.kind !== 'delete' && typeof target === 'string') {
      dialogError.value = playlistNameError(name, lists.value, action.kind === 'rename' ? action.list.id : undefined)
      if (dialogError.value) return
    }
    busy.value = true
    try {
      if (action.kind === 'delete') {
        await apiDeletePlaylist(action.list.id)
        lists.value = lists.value.filter(list => list.id !== action.list.id)
        if (generation === pageGeneration) {
          deleted(action.list.id)
          notify('已删除歌单')
        }
      } else if (action.kind === 'rename') {
        await apiRenamePlaylist(action.list.id, name)
        const saved = lists.value.find(list => list.id === action.list.id)
        if (saved) saved.name = name
      } else if (action.kind === 'add' && typeof target !== 'string') {
        const count = await apiAddPlaylistTracks(target.id, action.tracks)
        const saved = lists.value.find(list => list.id === target.id)
        if (saved) saved.trackCount += count
        if (generation === pageGeneration) {
          notify(count ? `已添加 ${count} 首到「${target.name}」` : '所选曲目已在该歌单中')
        }
        if (count && currentId.value === target.id) await open(target.id)
      } else {
        const list = await apiCreatePlaylist(name, action.kind === 'add' ? action.tracks : [])
        if (!lists.value.some(saved => saved.id === list.id)) lists.value.unshift(list)
        // 账号失效可能使收藏夹页在写入期间关闭，此时只更新本地侧栏。
        if (generation === pageGeneration) {
          if (action.kind === 'create') created(list.id)
          else notify(`已新建「${list.name}」并添加 ${list.trackCount} 首`)
        }
      }
      dialog.value = null
      // 极早创建时，尚在途的启动请求可能只含旧歌单，需要重新读取完整摘要。
      void refresh()
    } catch (error) {
      if (generation !== pageGeneration) {
        dialog.value = null
        return
      }
      dialogError.value = typeof error === 'string' ? error : '保存歌单失败，请重试'
    } finally {
      busy.value = false
    }
  }

  /** 用原始分 P 标识修改一行，迟到的回执不覆盖新页面或打断当前播放。 */
  async function edit(track: Video, action: PlaylistDirection | 'remove'): Promise<void> {
    const list = current.value
    const generation = pageGeneration
    if (!list || busy.value || loading.value || !track.pages[0]) return
    busy.value = true
    try {
      await apiEditPlaylistTrack(list.id, track.bvid, track.pages[0].cid, action)
      if (action === 'remove') void refresh()
      if (currentId.value === list.id) await open(list.id)
    } catch {
      if (generation === pageGeneration) notify('更新歌单曲目失败，请重试', 'error')
    } finally {
      busy.value = false
    }
  }

  return { lists, listError, current, tracks, loading, loadError, busy, dialog, dialogError, refresh, open, show, submit, edit }
}
