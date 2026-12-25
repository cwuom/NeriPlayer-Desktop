import type { Ref } from 'vue'
import { keepAsWritten, sameLabels } from '@/modules/mods/app/labels'
import type { TrackInfo } from '@/types/track'
import { publishMediaMetadata } from './mediaMetadata'

/** 编辑当前曲目信息，保留编辑前的副本以便还原 */
export function createTrackEditing(currentTrack: Ref<TrackInfo | null>, queue: Ref<TrackInfo[]>) {
  // 编辑当前曲目信息
  let originalTrackInfo: TrackInfo | null = null

  // 副本只属于编辑时的那一首：换歌后既不能拿来还原别的歌，也不能挡住新歌自己的副本
  function originalOfCurrentTrack(): TrackInfo | null {
    const track = currentTrack.value
    if (!originalTrackInfo || !track || originalTrackInfo.id !== track.id) return null
    return (originalTrackInfo.playlistKey ?? '') === (track.playlistKey ?? '') ? originalTrackInfo : null
  }

  function updateCurrentTrackInfo(patch: Partial<TrackInfo>) {
    if (!currentTrack.value) return
    if (!originalOfCurrentTrack()) {
      originalTrackInfo = { ...currentTrack.value }
    }
    const next = { ...currentTrack.value, ...patch }
    if (!sameLabels(next, currentTrack.value)) keepAsWritten(next)
    currentTrack.value = next
  }

  /** 更新当前曲目 syncPayload (合并字段), 并同步到队列中同 id 曲目 */
  function patchCurrentTrackSyncPayload(
    nextPayload: Record<string, unknown> | null | undefined,
  ) {
    if (!currentTrack.value) return
    const payload = nextPayload ? { ...nextPayload } : undefined
    updateCurrentTrackInfo({ syncPayload: payload })
    const trackId = currentTrack.value.id
    if (!trackId) return
    queue.value = queue.value.map((item) =>
      item.id === trackId ? { ...item, syncPayload: payload } : item,
    )
  }

  function restoreOriginalTrackInfo() {
    const original = originalOfCurrentTrack()
    if (!original) return
    currentTrack.value = { ...original }
    originalTrackInfo = null
  }

  function hasOriginalTrackInfo() {
    return originalOfCurrentTrack() !== null
  }

  /** 模组改了显示的歌名、歌手和封面，或者要改回来。`change` 没改时返回传进去的那一首 */
  function relabelTracks(change: (track: TrackInfo) => TrackInfo) {
    let changed = false
    const next = queue.value.map((track) => {
      const relabeled = change(track)
      if (relabeled !== track) changed = true
      return relabeled
    })
    if (changed) queue.value = next
    const track = currentTrack.value
    const shown = track && change(track)
    if (!shown || shown === track) return
    currentTrack.value = shown
    publishMediaMetadata(shown)
  }

  return { relabelTracks, updateCurrentTrackInfo, patchCurrentTrackSyncPayload, restoreOriginalTrackInfo, hasOriginalTrackInfo }
}
