/** 本机歌单的曲目转换与缓存匹配，只处理已获取的分 P 和本地索引。 */
import type { CachedTrackItem, PlaylistSummary, Video } from '@/types/music'

/** 校验已去除首尾空白的歌单名称，改名时忽略自身，按 Unicode 字符计数以匹配 Rust。 */
export function playlistNameError(name: string, lists: PlaylistSummary[], exceptId?: number): string {
  if (!name || Array.from(name).length > 60) return '请输入 1 至 60 个字符的歌单名称'
  if (/\p{Cc}/u.test(name)) return '歌单名称不能包含控制字符'
  if (lists.some(list => list.id !== exceptId && list.name === name)) return '已有同名歌单，请换个名称'
  return ''
}

/**
 * 将选中的分 P 按原合集顺序拆成独立曲目，保留原始 P 号。
 * 省略 cid 集合时选取全部，空集合表示未选。缓存档位可能随清理或下载变化，不随歌单固化。
 */
export function playlistTracks(video: Video, cids?: ReadonlySet<number>): Video[] {
  const { cachedQuality, playlistQualities, ...source } = video
  const result: Video[] = []
  const seen = new Set<number>()
  for (const page of source.pages) {
    if (page.cid <= 0 || seen.has(page.cid) || (cids && !cids.has(page.cid))) continue
    seen.add(page.cid)
    result.push({ ...source, duration: page.duration, pages: [{ ...page }] })
  }
  return result
}

/**
 * 用已核对磁盘的缓存列表匹配每首歌的可用档位，不读取或传递文件路径。
 * 歌单连播期间可能修改音质，因此只记录候选档位，真正点播时再选择。
 */
export function withPlaylistQualities(
  tracks: Video[], cache: Pick<CachedTrackItem, 'bvid' | 'cid' | 'qualityId'>[],
): Video[] {
  const available = new Map<string, number[]>()
  for (const item of cache) {
    const key = `${item.bvid}|${item.cid}`
    const choices = available.get(key)
    if (choices) choices.push(item.qualityId)
    else available.set(key, [item.qualityId])
  }
  return tracks.map(track => {
    const playlistQualities = available.get(`${track.bvid}|${track.pages[0]?.cid}`)
    return playlistQualities ? { ...track, playlistQualities } : track
  })
}

/** 缓存行按用户指定的档位点播，歌单优先使用当前偏好，缺少该档位时先尝试同分 P 的已有缓存。 */
export function playbackQuality(video: Video, preferred: number): number {
  if (video.cachedQuality) return video.cachedQuality
  const choices = video.playlistQualities
  return choices?.length && !choices.includes(preferred) ? choices[0] : preferred
}
