/** 将云盘对象适配为独立队列项，并在发起桌面上传前检查本地文件。 */
import type { R2Track, Video } from '@/types/music'

/** 文件选择器与批量上传校验共用的音频扩展名，最终校验由桌面端执行。 */
export const R2_AUDIO_EXTENSIONS = ['.mp3', '.m4a', '.aac', '.flac', '.ogg', '.opus', '.wav']

/** 桌面端单个对象的上传上限，单位为字节。 */
const MAX_FILE_BYTES = 512 * 1024 * 1024

/**
 * 检查用户选择的一首音频，返回空串表示可以交给桌面端处理。
 * @param file 只检查文件名与字节数，提前阻止无效文件进入上传队列。
 */
export function r2FileError(file: Pick<File, 'name' | 'size'>): string {
  if (!R2_AUDIO_EXTENSIONS.some(ext => file.name.toLowerCase().endsWith(ext))) return '不支持该音频格式'
  if (!file.size) return '不能上传空文件'
  if (file.size > MAX_FILE_BYTES) return '单个文件不能超过 512 MiB'
  return ''
}

/**
 * 生成单曲快照，复用同一云端对象的作者、时长与封面，不携带对象路径或凭据。
 * @param track 云存储列表行，同名文件按所在桶和对象标识区分。
 * @param coverUrl 桥接层生成的本地协议地址，无授权封面时传空串。
 */
export function r2Video(track: R2Track, coverUrl = ''): Video {
  // 第三方上传的对象可能没有秒数，未知时长保留为零，等音频元素读取真实元数据。
  const duration = track.duration && Number.isSafeInteger(track.duration) && track.duration > 0 ? track.duration : 0
  return {
    bvid: 'R2' + track.id,
    r2Id: track.id,
    aid: 0,
    title: track.title,
    ownerName: track.artist?.trim() || '未知作者',
    ownerMid: 0,
    pic: coverUrl,
    duration,
    pages: [{ cid: 1, page: 1, part: track.title, duration }],
  }
}
