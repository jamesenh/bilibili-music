/**
 * 音乐与 B 站数据模型契约。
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
}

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
