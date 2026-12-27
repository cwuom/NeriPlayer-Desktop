import type { Ref } from 'vue'
import { keepAsWritten, sameLabels } from '@/modules/mods/app/labels'
import { isSameSong } from '@/modules/mods/app/sameSong'
import type { TrackInfo } from '@/types/track'
import { publishMediaMetadata } from './mediaMetadata'

/** 编辑当前曲目信息，保留编辑前的副本以便还原 */
export function createTrackEditing(currentTrack: Ref<TrackInfo | null>, queue: Ref<TrackInfo[]>) {
  // 每首歌第一次编辑前的副本。换歌后改动仍留在队列里，切回来还要能还原，所以各记各的
  let originals: TrackInfo[] = []

  function originalOfCurrentTrack(): TrackInfo | undefined {
    const track = currentTrack.value
    return track ? originals.find(item => (item.playlistKey ?? '') === (track.playlistKey ?? '') && isSameSong(item, track)) : undefined
  }

  /**
   * 编辑当前曲目，队列里的同一首一起改：切走再切回来播放的是队列里的那一份（#202）。
   * 同步来的多集视频每一集的 id 都一样，不能把这一集的名字写到别的集上
   */
  function patchCurrentTrack(patch: Partial<TrackInfo>) {
    const track = currentTrack.value
    if (!track) return
    currentTrack.value = { ...track, ...patch }
    if (!track.id || !queue.value.some(item => isSameSong(item, track))) return
    queue.value = queue.value.map(item => (isSameSong(item, track) ? { ...item, ...patch } : item))
  }

  function updateCurrentTrackInfo(patch: Partial<TrackInfo>) {
    const track = currentTrack.value
    if (!track) return
    if (!originalOfCurrentTrack()) originals.push({ ...track })
    const next = { ...track, ...patch }
    if (!sameLabels(next, track)) keepAsWritten(next)
    patchCurrentTrack(patch)
  }

  /** 更新当前曲目 syncPayload (合并字段), 并同步到队列中的同一首 */
  function patchCurrentTrackSyncPayload(
    nextPayload: Record<string, unknown> | null | undefined,
  ) {
    updateCurrentTrackInfo({ syncPayload: nextPayload ? { ...nextPayload } : undefined })
  }

  function restoreOriginalTrackInfo() {
    const original = originalOfCurrentTrack()
    if (!original) return
    originals = originals.filter(item => item !== original)
    const { title, artist, album, coverUrl, syncPayload } = original
    patchCurrentTrack({ title, artist, album, coverUrl, syncPayload })
  }

  function hasOriginalTrackInfo() {
    return !!originalOfCurrentTrack()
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
