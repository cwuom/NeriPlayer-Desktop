import { invoke } from '@tauri-apps/api/core'
import type { TrackInfo } from '@/types/track'

/** 推送元数据到后端镜像, 供系统媒体会话(SMTC/MPRIS)展示标题/歌手/封面/时长（PB-01）。`shown` 是模组换上的两行字。
 *  换歌时带上播放请求号：请求和元数据分两次发出，后端先收到哪个都不会把新歌配上旧歌的进度 */
export function publishMediaMetadata(
  track: TrackInfo,
  shown?: { title: string | null, subtitle: string | null },
  requestGeneration?: number,
) {
  void invoke('update_media_metadata', {
    id: track.id,
    title: shown?.title ?? track.title,
    artist: shown?.subtitle ?? track.artist,
    album: track.album || '',
    coverUrl: track.coverUrl || null,
    durationMs: track.durationMs || 0,
    requestGeneration,
  }).catch(() => {})
}
