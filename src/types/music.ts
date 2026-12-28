/**
 * 音乐、B 站和云存储的数据模型契约。
 * 全量与 Rust 侧 `#[serde(rename_all = "camelCase")]` 序列化字段保持一致，
 * 并沿用多P领域铁律：展示时长与播放 cid 一律取分P自身。
 */

/** 表示一首分P曲目，时长单位为秒。 */
export interface Page {
  cid: number
  page: number
  part: string
  duration: number
}

/** 表示视频元数据，pages 由详情接口补全。 */
export interface Video {
  /** 仅云盘队列携带对象标识，禁止将其当作 B 站视频解析。 */
  r2Id?: string
  bvid: string
  aid: number
  title: string
  pic: string
  ownerName: string
  ownerMid: number
  duration: number
  pages: Page[]
  /** 从本地缓存行点播时使用该行的实际档位。 */
  cachedQuality?: number
  /** 仅供本机歌单队列选档，按同一分 P 的可用缓存记录生成，不持久化。 */
  playlistQualities?: readonly number[]
}

/** R2 目的地的公开部分，空前缀代表桶根目录。 */
interface R2Location {
  /** Cloudflare 账户标识。 */
  accountId: string
  /** 默认辖区的私有桶名。 */
  bucket: string
  /** 已连接时，非空目录统一以斜线结尾。 */
  prefix: string
}

/** 活跃连接的公开摘要，兼容没有自动缓存设置的旧响应。 */
export interface R2Status extends R2Location {
  /** 本次连接专用的随机标识，用于拒绝上次连接中排队的自动上传。 */
  connectionId?: string
  /** 当前电脑是否明确允许将新开播的 B 站曲目上传到此目录。 */
  autoCache?: boolean
}

/** 仅连接命令接收一次完整配置，前端禁止保存和打印，系统凭据由 Rust 管理。 */
export interface R2Config extends R2Location {
  /** 限定到目标桶的 S3 访问密钥标识。 */
  accessKeyId: string
  /** 仅由桌面端保管并用于 R2 请求签名。 */
  secretAccessKey: string
}

/** 云存储统一返回的歌曲信息，展示不依赖本机曲库或 B 站。 */
export interface CloudTrack {
  /** 按存储位置和完整对象键区分队列项。 */
  id: string
  /** 含目录的原始对象名，仅用于展示和筛选。 */
  key: string
  /** 从云端资料读取曲名，旧文件回退为文件名。 */
  title: string
  /** 云端保存的作者，未知时为空。 */
  artist?: string
  /** 曲目自身的秒数，未知时由播放器补齐。 */
  duration?: number
  /** 授权的图片标识，不把云盘内容当作远端地址。 */
  coverId?: string
  /** 服务器列出的对象字节数。 */
  sizeBytes: number
}

/** R2 作为第一个存储服务，沿用通用歌曲信息。 */
export type R2Track = CloudTrack

/** 受控本地协议一次只授权当前点播的文件。 */
export interface R2Audio {
  /** 当前播放的本地文件标识，切歌后立即失效。 */
  localPath: string
  /** 传给 convertFileSrc 的本地协议名。 */
  protocol: string
}

/** 本机歌单的侧栏摘要，曲目只在进入歌单时加载。 */
export interface PlaylistSummary {
  /** 本机曲库分配的稳定编号，改名不改变导航地址。 */
  id: number
  /** 去除首尾空白后的歌单名，最多 60 个字符。 */
  name: string
  /** 按 bvid 和 cid 去重后的曲目数。 */
  trackCount: number
}

/** 在歌单中移动一个位置，以分 P 标识定位，避免传递可能失效的行号。 */
export type PlaylistDirection = 'up' | 'down'

/** 持久化的下载进度只统计已经完整写入的分P。 */
export interface DownloadTask {
  bvid: string
  title: string
  state: 'pending' | 'running' | 'paused' | 'failed' | 'done'
  totalPages: number
  donePages: number
  pageIndex: number
  bytesDone: number
  error: string
}

/** 下载操作只影响本机任务记录，移除任务保留已有音频。 */
export type TaskAction = 'pause' | 'resume' | 'remove' | 'pauseAll' | 'resumeAll' | 'clearDone'

/** 表示一页搜索结果及其分页统计。 */
export interface SearchResult {
  videos: Video[]
  page: number
  totalPages: number
  total: number
}

/** 表示后端完成音频解析与本地落盘后的播放载荷。 */
export interface ResolvedAudio {
  localPath: string
  bvid: string
  cid: number
  qualityId: number
  codec: string
  bandwidth: number
  fromCache: boolean
}

export type PlayMode = 'sequence' | 'list_loop' | 'single_loop' | 'shuffle'

/** 原生托盘只发送预定义操作，播放和队列决策仍由主窗口执行。 */
export type TrayAction = 'previous' | 'toggle' | 'next' | 'volumeDown' | 'volumeUp' | 'mute' | 'quit'

/** 系统播放菜单实际可用的平台，空值表示窗口将按系统默认方式关闭。 */
export type TrayPlatform = 'windows' | 'macos' | null

/** 与 Rust TrayPlayback 对应的最小播放快照，不传路径、封面和播放进度。 */
export interface TrayPlayback {
  /** 已选分 P 的曲名，未选曲时传空字符串。 */
  title: string
  /** 当前曲目的作者，无记录时传空字符串。 */
  artist: string
  /** 音频是否实际在播放。 */
  playing: boolean
  /** 解析下载过程中临时禁用播放按钮。 */
  resolving: boolean
  /** 已选曲目或队列有待播项时允许切歌。 */
  hasTracks: boolean
  /** 保留静音状态或零音量下的恢复入口。 */
  muted: boolean
  /** 取整的音量百分比，范围为 0 至 100。 */
  volume: number
}

export type AudioQuality = 30280 | 30232 | 30216 | 30250 | 30251

/** 定义音质选择器的标识与中文展示文案。 */
export interface QualityOption {
  id: AudioQuality
  label: string
  desc: string
}

/** 播放偏好使用百分比音量和毫秒位置，与旧版配置单位一致。 */
export interface Preferences {
  volume: number
  muted: boolean
  playMode: PlayMode
  quality: AudioQuality
  lastBvid: string
  lastCid: number
  lastPositionMs: number
}

/** 常规音质选项；具体可用档位以音轨接口为准。 */
export const QUALITY_OPTIONS: QualityOption[] = [
  { id: 30280, label: '192K 高品质', desc: '常规最高音质' },
  { id: 30232, label: '132K 标准', desc: '标准音质' },
  { id: 30216, label: '64K 流畅', desc: '省流模式' },
]

/** 保存队列项及零起始分P索引，标识包含 cid。 */
export interface QueueItem {
  id: string
  video: Video
  pageIndex: number
}

/** 保存最近播放分P的展示数据与 Unix 毫秒时间戳。 */
export interface PlayHistoryItem {
  bvid: string
  cid: number
  pageIndex: number
  title: string
  part: string
  artist: string
  cover: string
  duration: number
  playedAt: number
}

/** 保存本地缓存列表展示所需的分P、音质与本地路径信息。 */
export interface CachedTrackItem {
  fileName: string
  bvid: string
  cid: number
  pageIndex: number
  title: string
  part: string
  artist: string
  cover: string
  duration: number
  qualityId: number
  codec: string
  bandwidth: number
  sizeBytes: number
  cachedAt: number
  filePath: string
}

/** 表示账号可读取的收藏夹条目。 */
export interface FavFolder {
  id: number
  title: string
  mediaCount: number
  isPrivate: boolean
}

/** 表示收藏夹内的一页视频及翻页标记。 */
export interface FavPage {
  videos: Video[]
  mediaId: number
  mediaCount: number
  hasMore: boolean
}

/** 保存公开账号信息与登录标志，不包含 Cookie。 */
export interface UserInfo {
  isLogin: boolean
  uname: string
  mid: number
  avatar: string
}

/** 账号检测保留原有公开资料字段，额外区分未导入凭据和已有凭据失效。 */
export interface AccountCheck extends UserInfo {
  /** 检测前是否存在本地会话，不代表服务端仍认可该会话。 */
  hasSession: boolean
}

/** 只有官网明确否认现有会话时才标记过期，网络异常单独展示。 */
export type AccountStatus = 'loggedOut' | 'loggedIn' | 'expired' | 'unavailable'

/** 打开网页只等待系统调度，客户端登录和退出分别以文件写入、删除成功为准。 */
export type AccountOperation = 'idle' | 'opening' | 'saving' | 'logout'
