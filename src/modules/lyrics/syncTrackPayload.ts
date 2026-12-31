/**
 * 把当前曲目的 syncPayload / 展示字段回写到本地歌单, 供下次同步上传
 * 对齐 Android: 编辑歌词 / 偏移写入 SongItem 后触发同步
 */
import { invoke } from '@tauri-apps/api/core'
import { persistUserData } from '@/modules/persistence/userData'
import { originalOf } from '@/modules/mods/app/labels'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'

const log = createLogger('sync-track-payload')

function inferTrackSource(trackId: string, source?: string | null): string {
  if (source) return source
  if (trackId.startsWith('netease:')) return 'netease'
  if (trackId.startsWith('qq:')) return 'qq'
  if (trackId.startsWith('bilibili:')) return 'bilibili'
  if (trackId.startsWith('youtube:')) return 'youtube'
  if (trackId.startsWith('subsonic:')) return 'subsonic'
  if (trackId.startsWith('mod:')) return 'mod'
  return 'local'
}

export function toBackendTrack(shown: TrackInfo) {
  // 模组改过的歌名只用来显示
  const track = originalOf(shown)
  return {
    id: track.id,
    title: track.title,
    artist: track.artist,
    album: track.album || '',
    duration_ms: track.durationMs || 0,
    cover_url: track.coverUrl || null,
    url: track.audioUrl || '',
    source: inferTrackSource(track.id, track.source),
    added_at: Math.max(0, Math.round(track.addedAt || 0)),
    sync_payload: track.syncPayload ?? null,
    playlist_key: track.playlistKey ?? null,
  }
}

/**
 * 将 track 写回所有包含该曲的本地歌单 (playlistId 可选限定)
 * 返回更新条数; 0 表示歌单中没有该曲 (仍可只更新内存中的 currentTrack), null 表示没写成
 */
export async function persistTrackSyncPayload(
  track: TrackInfo | null | undefined,
  playlistId?: number | null,
): Promise<number | null> {
  if (!track?.id) return 0
  try {
    const updated = await persistUserData<number>('update_playlist_track', {
      playlistId: playlistId ?? null,
      track: toBackendTrack(track),
    })
    return Number(updated) || 0
  } catch (e) {
    log.warn('persistTrackSyncPayload failed:', e)
    return null
  }
}

/** 歌词里可以单独改的部分 */
export type LyricPart = 'original' | 'translated' | 'romanized'

/** 这次没有改的部分：播放中的那份可能还没收到别的设备改的，不能拿它盖回去 */
export interface UntouchedLyrics {
  /** 播放中的那份里存着的 */
  keeps: readonly LyricPart[]
  /** 只是取来显示、还没存过的，别处没有更新的就跟着这次一起存 */
  shown: readonly LyricPart[]
}

/** 歌词编辑另记一份覆盖记录：不在任何歌单里的歌也能同步出去（对齐 Android SyncLyricOverrideStore）。
 *  返回的曲目带着最后记下的歌词，歌单里也要存这一份 */
export async function recordLyricOverride(track: TrackInfo, untouched: UntouchedLyrics): Promise<TrackInfo> {
  try {
    const saved = await invoke<Record<string, unknown> | null>('record_lyric_override', { track: toBackendTrack(track), untouched })
    return saved ? { ...track, syncPayload: { ...track.syncPayload, ...saved } } : track
  } catch (e) {
    log.warn('recordLyricOverride failed:', e)
    return track
  }
}
