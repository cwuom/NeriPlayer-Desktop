import { triggerRef, type Ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { trackPartId } from '@/modules/lyrics/lyricOffsetKey'
import type { TrackInfo } from '@/types/track'

/** 推送元数据到后端镜像, 供系统媒体会话(SMTC/MPRIS)展示标题/歌手/封面/时长（PB-01）。`shown` 是模组换上的两行字。
 *  换歌时带上播放请求号：请求和元数据分两次发出，后端先收到哪个都不会把新歌配上旧歌的进度 */
export function publishMediaMetadata(
  track: TrackInfo,
  shown?: { title: string | null, subtitle: string | null },
  requestGeneration?: number,
) {
  void invoke('update_media_metadata', {
    id: trackPartId(track),
    title: shown?.title ?? track.title,
    artist: shown?.subtitle ?? track.artist,
    album: track.album || '',
    coverUrl: track.coverUrl || null,
    durationMs: track.durationMs || 0,
    requestGeneration,
  }).catch(() => {})
}

/** B 站分 P 的 cid 有时到取流才知道，补上后标识就和选歌时推的（`previousId`）不一样了。
 *  元数据和歌词按标识配对，两边一起重新推；曲目是就地改的，要通知一声歌词那边才会重算 */
export function announceResolvedPart(currentTrack: Ref<TrackInfo | null>, previousId: string, requestGeneration: number) {
  const track = currentTrack.value
  if (!track || trackPartId(track) === previousId) return
  triggerRef(currentTrack)
  publishMediaMetadata(track, undefined, requestGeneration)
}
