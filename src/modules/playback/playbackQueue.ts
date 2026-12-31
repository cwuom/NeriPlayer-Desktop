import { resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import type { TrackInfo } from '@/types/track'

export interface PlaybackQueueTrackIdentity {
  id: string
  playlistKey?: string
}

export function resolvePlaybackQueueStartIndex(
  tracks: readonly PlaybackQueueTrackIdentity[],
  requestedTrackId?: string,
  requestedPlaylistKey?: string,
): number {
  if (tracks.length === 0) return -1

  const normalizedPlaylistKey = requestedPlaylistKey?.trim()
  if (normalizedPlaylistKey) {
    const requestedIndex = tracks.findIndex(
      track => track.playlistKey === normalizedPlaylistKey,
    )
    if (requestedIndex >= 0) return requestedIndex
  }

  const normalizedTrackId = requestedTrackId?.trim()
  if (!normalizedTrackId) return 0

  const requestedIndex = tracks.findIndex(track => track.id === normalizedTrackId)
  return requestedIndex >= 0 ? requestedIndex : 0
}

/**
 * 房间只同步队列的最新样子，不说这次是换了一批歌还是增删了几首，要靠前后对比判断：
 * 原来的歌一首不剩，或者同时有歌进出（换掉当前一首除外），就是整队换掉。
 * 别人换成其中几首、或者只换了顺序的同一批歌，和删歌、拖动分不出来，按增删算；本机自己换的不靠这里判断
 */
export function isQueueReplacement(
  before: readonly PlaybackQueueTrackIdentity[],
  after: readonly PlaybackQueueTrackIdentity[],
): boolean {
  const beforeIds = new Set(before.map(track => track.id))
  const afterIds = new Set(after.map(track => track.id))
  if (beforeIds.size === 0) return false
  const removed = [...beforeIds].filter(id => !afterIds.has(id)).length
  const added = [...afterIds].filter(id => !beforeIds.has(id)).length
  if (removed === beforeIds.size) return true
  return added > 0 && removed > 0 && !(added === 1 && removed === 1)
}

/**
 * 找回某个队列条目当前的下标。先按对象本身找；条目被换成新对象（如下载文件删除后清空 audioUrl）时，
 * 再按 id + playlistKey 找离原下标最近的同一首。已经不在队列里返回 -1
 */
export function resolveQueueEntryIndex<T extends PlaybackQueueTrackIdentity>(
  tracks: readonly T[],
  entry: T,
  hintIndex: number,
): number {
  const exact = tracks.indexOf(entry)
  if (exact >= 0) return exact
  const sameEntry = (track: T) => track.id === entry.id && (track.playlistKey ?? '') === (entry.playlistKey ?? '')
  let best = -1
  tracks.forEach((track, index) => {
    if (sameEntry(track) && (best < 0 || Math.abs(index - hintIndex) < Math.abs(best - hintIndex))) best = index
  })
  return best
}

/** 是不是同一首。同步来的分 P 共用视频的 id，两边都知道是哪一 P 时不一样才算两首 */
export function isSameSong(one: TrackInfo, other: TrackInfo): boolean {
  if (one.id !== other.id) return false
  const parts = [resolveBiliVideoSkipCid(one), resolveBiliVideoSkipCid(other)]
  return parts[0] === parts[1] || parts.includes(null)
}

/** 用来去重、比对选中的歌，知道是哪一 P 的分开算 */
export const songPartKey = (track: TrackInfo): string => `${track.id}|${resolveBiliVideoSkipCid(track) ?? ''}`
