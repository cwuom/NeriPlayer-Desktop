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
