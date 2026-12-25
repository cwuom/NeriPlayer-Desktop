// 洛雪脚本只会按编号给地址，歌由应用自己的搜索来找
import { invoke } from '@tauri-apps/api/core'
import type { TrackInfo } from '@/types/track'
import type { MatchCandidate } from '../app/songMatch'
import { modMediaUriOf, MOD_SOURCE } from '../songRef'
import { lxTrackId, readLxId, type LxPlatform, type LxSongId } from './platforms'

interface BackendLxSong { title: string, artist: string, album: string, durationMs: number, coverUrl: string | null, id: unknown }
export interface LxSearchSong extends MatchCandidate { coverUrl: string, id: LxSongId }

/** `page` 从 1 开始，翻到头是空的 */
export async function searchLxPlatform(platform: LxPlatform, query: string, page = 1): Promise<LxSearchSong[]> {
  const found = await invoke<BackendLxSong[]>('lx_search', { platform, query, page })
  return found.flatMap(({ title, artist, album, durationMs, coverUrl, id }) => {
    const known = readLxId(id)
    return known ? [{ title, artist, album, durationMs, coverUrl: coverUrl ?? '', id: known }] : []
  })
}

/** 网易云的歌就是应用里的网易云歌曲，另外两个平台的归洛雪音源所有 */
export function lxTrack(platform: LxPlatform, song: LxSearchSong): TrackInfo | null {
  const { title, artist, album, durationMs, coverUrl } = song
  const shown = { title, artist, album, durationMs, coverUrl, audioUrl: '' }
  if (platform === 'wy') return { ...shown, id: `netease:${song.id.songmid}`, source: 'netease' }
  const id = lxTrackId({ platform, id: song.id })
  if (!id) return null
  const syncPayload = { channelId: MOD_SOURCE, audioId: id.slice(MOD_SOURCE.length + 1), mediaUri: modMediaUriOf({ id }) }
  return { ...shown, id, source: MOD_SOURCE, syncPayload }
}
