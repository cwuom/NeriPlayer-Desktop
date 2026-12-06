import { invoke } from '@tauri-apps/api/core'
import type { TrackInfo } from '@/types/track'

/** 推送元数据到后端镜像, 供系统媒体会话(SMTC/MPRIS)展示标题/歌手/封面/时长（PB-01） */
export function publishMediaMetadata(track: TrackInfo) {
  void invoke('update_media_metadata', {
    id: track.id,
    title: track.title,
    artist: track.artist,
    album: track.album || '',
    coverUrl: track.coverUrl || null,
    durationMs: track.durationMs || 0,
  }).catch(() => {})
}
