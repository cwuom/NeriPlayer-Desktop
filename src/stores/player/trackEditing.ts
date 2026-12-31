import type { Ref } from 'vue'
import { keepAsWritten, labelsOf, originalOf, relabeled } from '@/modules/mods/app/labels'
import { isSameSong } from '@/modules/mods/app/sameSong'
import { resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import {
  clearedLabels, customLabels, keepingCustomInfo, withoutCustomInfo, withUpdatedCustomInfoPayload, type CustomInfo,
} from '@/modules/lyrics/customInfo'
import type { TrackInfo } from '@/types/track'
import { publishMediaMetadata } from './mediaMetadata'

/** 改用户动过的几项。其余几项可能是模组改来显示的，仍要认得出原来的样子，`original` 是改之前的 */
function edited(track: TrackInfo, original: TrackInfo, patch: Partial<TrackInfo>): TrackInfo {
  const shown = { ...track, ...patch }
  if (!('title' in patch || 'artist' in patch || 'coverUrl' in patch)) return shown
  const own = { ...original, ...patch }
  keepAsWritten(own)
  return relabeled(own, labelsOf(shown))
}

/** 编辑当前曲目信息，以及还原成编辑前的样子 */
export function createTrackEditing(currentTrack: Ref<TrackInfo | null>, queue: Ref<TrackInfo[]>, queueIndex: Readonly<Ref<number>>) {
  /**
   * 队列里和正在播放的是同一首的那些。同步来的分 P 可能共用一个 id，又不一定都知道是哪一集：
   * 有连哪一集也一样的，就不碰说不准的；不知道放的是哪一集、又有好几种可能的，只认正在播放的那一格
   */
  function queuedCopies(track: TrackInfo): Set<TrackInfo> {
    const same = track.id ? queue.value.filter(item => isSameSong(item, track)) : []
    if (new Set(same.map(resolveBiliVideoSkipCid)).size <= 1) return new Set(same)
    const part = resolveBiliVideoSkipCid(track)
    const playing = queue.value[queueIndex.value]
    return new Set(same.filter(item => resolveBiliVideoSkipCid(item) === part && (part || item === playing)))
  }

  /** 切走再切回来播放的是队列里的那一份，所以两处一起改（#202）。`patchFor` 按每一份自己的内容给出改动 */
  function changeCurrentTrack(patchFor: (track: TrackInfo, original: TrackInfo) => Partial<TrackInfo>) {
    const track = currentTrack.value
    if (!track) return
    const copies = queuedCopies(track)
    // 改了一份以后，和它显示得一样的就认不出原来的样子了，先都取出来
    const originals = new Map([track, ...copies].map(item => [item, originalOf(item)]))
    const change = (item: TrackInfo, original: TrackInfo) => edited(item, original, patchFor(item, original))
    currentTrack.value = change(track, originals.get(track)!)
    if (copies.size) {
      queue.value = queue.value.map(item => (copies.has(item) ? change(item, originals.get(item)!) : item))
    }
  }

  function updateCurrentTrackInfo(patch: Partial<TrackInfo>) {
    changeCurrentTrack(() => patch)
  }

  /** 用户改的歌名、歌手和封面，连同改之前的样子记进载荷。队列里那一份可能来自别处，各记各的 */
  function saveCustomTrackInfo(info: CustomInfo) {
    const { matchedSongId: _, ...labels } = info
    changeCurrentTrack((track, original) => ({
      ...labels,
      ...clearedLabels(track.syncPayload, info, labelsOf(original)),
      syncPayload: withUpdatedCustomInfoPayload(track.syncPayload, info, labelsOf(original)),
    }))
  }

  /** 更新当前曲目 syncPayload (合并字段), 并同步到队列中的同一首；歌曲信息各留各的 */
  function patchCurrentTrackSyncPayload(
    nextPayload: Record<string, unknown> | null | undefined,
  ) {
    const playing = currentTrack.value
    changeCurrentTrack(track => ({
      syncPayload: track === playing ? nextPayload ?? undefined : keepingCustomInfo(nextPayload ?? undefined, track.syncPayload),
    }))
  }

  /** 还原 `labels`，不给就是所有改过的。返回还原了哪几项 */
  function restoreOriginalTrackInfo(labels = customLabels(currentTrack.value)) {
    if (labels.length) changeCurrentTrack((_, original) => withoutCustomInfo(original, labels))
    return labels
  }

  function hasOriginalTrackInfo() {
    return customLabels(currentTrack.value).length > 0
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

  return { relabelTracks, updateCurrentTrackInfo, saveCustomTrackInfo, patchCurrentTrackSyncPayload, restoreOriginalTrackInfo, hasOriginalTrackInfo }
}
