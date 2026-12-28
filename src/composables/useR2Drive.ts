/** 管理 R2 连接与可见列表，手动上传和成功点播后的自动缓存共用串行队列。 */
import { computed, reactive, ref, shallowRef } from 'vue'
import {
  apiConnectR2, apiDisconnectR2, apiListR2Tracks, apiR2Status, apiSetCloudAutoCache,
  apiUploadR2Cached, apiUploadR2File, isTauri,
} from '@/services/tauriBridge'
import type { CachedTrackItem, R2Config, R2Status, R2Track } from '@/types/music'
import { r2FileError } from '@/utils/r2'

/** 文件选择器提供音频本身，已有缓存只传索引文件名，不传本地绝对路径。 */
type UploadSource = File | Pick<CachedTrackItem, 'fileName' | 'title' | 'part'>

/** 自动缓存只绑定成功播放时的连接，手动任务不受开关控制。 */
interface UploadJob {
  /** 文件选择器或本地分 P 索引中的单首歌曲。 */
  source: UploadSource
  /** 自动任务提交时必须由桌面端核对连接，手动上传留空。 */
  autoConnectionId?: string
}

/**
 * 主窗口只创建一个云盘实例，离开页面会释放列表，正在进行的批次可以继续。
 * @param clearTracks 连接断开后移除播放器内原桶的曲目，不影响本地队列。
 */
export function useR2Drive(clearTracks: () => void) {
  /** 浏览器预览不允许提交凭据或打开本机文件。 */
  const desktop = isTauri()
  /** 仅持有后端返回的公开连接信息，密钥不进入响应式数据。 */
  const status = shallowRef<R2Status | null>(null)
  /** 完整列表按后端返回顺序展示，播放时另建快照。 */
  const tracks = shallowRef<R2Track[]>([])
  /** 读操作与连接变更分开标记，避免页面切换解锁正在校验的表单。 */
  const loading = ref(false)
  /** 已保存的连接无法恢复时，仍可清除凭据或刷新重试。 */
  const restoreFailed = ref(false)
  /** 连接与断开互斥，写入期间不能开始新的上传。 */
  const changing = ref(false)
  /** 等待桌面端确认开关时禁止并发修改，手动上传仍可继续。 */
  const savingAuto = ref(false)
  /** 开关变更与列表刷新可以交错，早先发出的状态查询不能恢复旧设置。 */
  let settingRevision = 0
  /** 只展示桌面端整理的文案，禁止直接显示异常对象。 */
  const error = ref('')
  /** 切页、刷新和连接变更都会使旧列表结果失效。 */
  let generation = 0
  /** 后台批次结束时仅在当前页面刷新，避免离开后重新占用列表。 */
  let visible = false
  /** 启动恢复属于整个应用，切页只取消列表展示。手动更改连接时才丢弃未完成的恢复。 */
  let startup: Promise<R2Status | null> | undefined

  /** 启动时让桌面端恢复已验证的连接，界面只接收公开摘要，未打开云盘也可沿用自动缓存偏好。 */
  async function restore(): Promise<void> {
    if (!desktop || status.value || changing.value) return
    const request = startup ??= apiR2Status()
    try {
      const current = await request
      if (request === startup && !status.value) status.value = current
    } catch {
      // 查询失败保持自动缓存关闭，进入云存储页时再展示实际读取结果。
    } finally {
      if (request === startup) startup = undefined
    }
  }

  /** 进入或刷新时先读取桌面连接，离开时释放可见列表并使请求失效。 */
  async function open(active: boolean): Promise<void> {
    // 从一个本地页切到另一个本地页时没有云端列表需要取消，保留启动时的设置读取。
    if (!active && !visible) return
    const request = ++generation
    visible = active
    error.value = ''
    loading.value = false
    if (!visible) tracks.value = []
    if (!visible || !desktop || changing.value) return
    loading.value = true
    const revision = settingRevision
    try {
      const current = await (startup ?? apiR2Status())
      if (request !== generation) return
      restoreFailed.value = false
      if (status.value && (!current || current.connectionId !== status.value.connectionId)) {
        // 桌面连接已变化，旧桶的排队项和播放授权都不能跟随到新桶。
        clearTracks()
        resetUpload()
        completed.clear()
        tracks.value = []
        status.value = current
      } else if (revision === settingRevision && !savingAuto.value) {
        status.value = current
        if (!current?.autoCache) discardWaitingAuto()
      }
      const result = current ? await apiListR2Tracks() : []
      if (request === generation) tracks.value = result
    } catch (cause) {
      if (request === generation) {
        restoreFailed.value = !status.value
        error.value = typeof cause === 'string' ? cause : '读取云盘失败，请刷新重试'
      }
    } finally {
      if (request === generation) loading.value = false
    }
  }

  /** 手动连接会保存配置，断开或清除时删除凭据。失败时保持原来的云盘和播放队列。 */
  async function change(config: R2Config | null): Promise<void> {
    if (!visible || !desktop || changing.value || savingAuto.value ||
      (config ? loading.value || uploading.value : !canDisconnect.value)) return
    const request = ++generation
    startup = undefined
    changing.value = true
    loading.value = false
    error.value = ''
    try {
      if (config) status.value = await apiConnectR2(config)
      else {
        await apiDisconnectR2()
        status.value = null
      }
      restoreFailed.value = false
      clearTracks()
      tracks.value = []
      completed.clear()
      resetUpload()
    } catch (cause) {
      // 变更是全局操作，返回同一页时重新读取实际连接，原页面的错误不应跟随。
      if (request === generation) error.value = typeof cause === 'string' ? cause : '更改云盘连接失败，请重试'
    } finally {
      changing.value = false
    }
    if (visible && !error.value) await open(true)
  }

  /** 按提交时间排序，失败时保留队首供手动重试。 */
  let batch: UploadJob[] = []
  /** 同一次连接下已确认存在的缓存不重复自动上传，切换桶后重新判断。 */
  const completed = new Set<string>()
  /** 桌面断开连接会取消当前自动上传，令旧回执不能干扰新连接。 */
  let runId = 0
  /** 手动上传一次只接受一个批次，允许排在已开始的自动任务之后。 */
  const manualCount = ref(0)
  /** 上传数量以桌面端完成确认的曲目数为准。 */
  const uploaded = ref(0)
  /** 同名对象直接跳过，不算作新增。 */
  const skipped = ref(0)
  /** 计划处理的曲目总数，用于按首显示进度。 */
  const total = ref(0)
  /** 当前批次是否仍有在途上传。 */
  const uploading = ref(false)
  /** 当前请求可能已发出，只取消后续曲目，避免误报已上传的对象被撤回。 */
  const stopping = ref(false)
  /** 中途失败时暂停，等待用户手动重试或取消剩余曲目。 */
  const paused = ref(false)
  /** 进度与失败原因独立于页面错误，切回云盘仍可查看。 */
  const message = ref('')
  /** 失败批次需要先选择重试或取消，禁止无提示覆盖。 */
  const canUpload = computed(() => desktop && !!status.value && !changing.value &&
    !manualCount.value && !stopping.value && !paused.value)
  /** 断开会撤销自动任务，恢复失败也能清理失效凭据。手动上传期间需先结束或取消当前批次。 */
  const canDisconnect = computed(() => (!!status.value || restoreFailed.value) && !changing.value && !savingAuto.value &&
    !(uploading.value && manualCount.value))

  /** 清空已结束批次的统计与提示，避免显示上一个桶的上传记录。 */
  function resetUpload(): void {
    runId++
    batch = []
    manualCount.value = 0
    uploading.value = stopping.value = false
    total.value = uploaded.value = skipped.value = 0
    paused.value = false
    message.value = ''
  }

  /** 关闭自动缓存只清理未开始的自动任务，正在传输的文件等待桌面端确认。 */
  function discardWaitingAuto(): void {
    const old = batch
    batch = old.filter((item, index) => !item.autoConnectionId || (uploading.value && index === 0))
    total.value -= old.length - batch.length
    if (paused.value && old[0]?.autoConnectionId) {
      paused.value = batch.length > 0
      message.value = paused.value ? '已取消自动缓存，仍有手动任务待重试' : '已取消自动缓存'
    }
  }

  /** 开关只对当前连接生效，不补传之前播放的曲目，不改动手动上传任务。 */
  async function setAutoCache(enabled: boolean): Promise<void> {
    const id = status.value?.connectionId
    if (!id || !visible || changing.value || savingAuto.value || !!status.value?.autoCache === enabled) return
    savingAuto.value = true
    settingRevision++
    error.value = ''
    if (!enabled) discardWaitingAuto()
    try {
      await apiSetCloudAutoCache(id, enabled)
      if (status.value?.connectionId === id) {
        status.value = { ...status.value, autoCache: enabled }
        // 保存期间当前自动任务也可能失败并转入待重试状态，关闭后不能再重试。
        if (!enabled) discardWaitingAuto()
      }
    } catch (cause) {
      if (visible && status.value?.connectionId === id) {
        error.value = typeof cause === 'string' ? cause : '更新自动缓存设置失败，请重试'
      }
    } finally {
      settingRevision++
      savingAuto.value = false
    }
  }

  /** 仅消费播放器确认已成功开播的 B 站缓存文件，按真实文件名区分分 P 与音质。 */
  async function enqueuePlayed(item: Pick<CachedTrackItem, 'fileName' | 'title'>): Promise<void> {
    const connection = status.value
    if (!connection?.autoCache || !connection.connectionId || changing.value || savingAuto.value || stopping.value ||
      !item.fileName || completed.has(item.fileName) ||
      batch.some(job => 'fileName' in job.source && job.source.fileName === item.fileName)) return
    if (!batch.length) resetUpload()
    batch.push({ source: { ...item, part: item.title }, autoConnectionId: connection.connectionId })
    total.value++
    // 失败后的后续歌曲仍需等待用户明确重试，不能借下一次播放自动恢复。
    if (!paused.value) await resume()
  }

  /** 请求取消尚未开始的歌曲，已暂停时可以立即释放整个批次。 */
  function stop(): void {
    if (uploading.value) stopping.value = true
    else if (paused.value) {
      batch = []
      manualCount.value = 0
      paused.value = false
      message.value = '已取消剩余上传'
    }
  }

  /** 始终等待前一首返回后再发起下一首，重试从失败项开始，不重复上传成功项。 */
  async function resume(): Promise<void> {
    if (!batch.length || !status.value || changing.value || uploading.value) return
    const run = ++runId
    uploading.value = true
    paused.value = false
    try {
      while (batch.length && !stopping.value && !changing.value) {
        const { source: item, autoConnectionId } = batch[0]
        const title = 'fileName' in item ? item.part || item.title : item.name
        const action = autoConnectionId ? '正在自动缓存' : '正在上传'
        message.value = `${action} ${uploaded.value + skipped.value + 1}/${total.value} · ${title}`
        const added = 'fileName' in item ? await apiUploadR2Cached(item.fileName, autoConnectionId) : await apiUploadR2File(item)
        if (run !== runId) return
        if ('fileName' in item) completed.add(item.fileName)
        if (!autoConnectionId) manualCount.value--
        batch.shift()
        if (added) uploaded.value++
        else skipped.value++
      }
      message.value = uploaded.value + skipped.value === total.value ? '上传完成' : '已取消剩余上传'
    } catch (cause) {
      if (run !== runId) return
      paused.value = !stopping.value
      const reason = typeof cause === 'string' ? cause : '请检查网络和写入权限'
      message.value = `第 ${uploaded.value + skipped.value + 1} 首上传失败，${reason}`
    } finally {
      if (run === runId) {
        if (!paused.value) {
          batch = []
          manualCount.value = 0
        }
        uploading.value = stopping.value = false
        if (!status.value?.autoCache) discardWaitingAuto()
        // 正常结束、部分成功和超时都可能改变远端内容，刷新后以实际列表为准。
        if (visible && !changing.value) await open(true)
      }
    }
  }

  /** 先检查整批选择，避免因后续文件格式无效而产生部分上传。 */
  async function upload(items: readonly UploadSource[]): Promise<void> {
    if (!canUpload.value || !visible || !items.length) return
    if (!batch.length) resetUpload()
    for (const item of items) {
      if ('fileName' in item) continue
      const issue = r2FileError(item)
      if (issue) {
        if (batch.length) error.value = `${issue} · ${item.name}`
        else message.value = `${issue} · ${item.name}`
        return
      }
    }
    // 预先索引自动任务，避免一键上传大型缓存时为每首歌重新扫描整个队列。
    const waiting = new Map<string, UploadJob>()
    for (const job of batch) {
      if (job.autoConnectionId && 'fileName' in job.source) waiting.set(job.source.fileName, job)
    }
    // 已排队的自动任务与显式选择同一分 P 时，升级为手动任务，不向云端发送两份文件。
    for (const source of items) {
      const existing = 'fileName' in source ? waiting.get(source.fileName) : undefined
      if (existing) {
        if (uploading.value && existing === batch[0]) continue
        existing.autoConnectionId = undefined
      } else {
        batch.push({ source })
        total.value++
      }
      manualCount.value++
    }
    await resume()
  }

  return reactive({
    desktop, status, tracks, loading, changing, error, open, change, restore, restoreFailed,
    canDisconnect, savingAuto, setAutoCache, enqueuePlayed,
    uploaded, skipped, total, uploading, stopping, paused, canUpload, message, upload, resume, stop,
  })
}
