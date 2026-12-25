// 本地歌单和收藏的变化说给模组听
import { onScopeDispose, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { favoriteChanges } from '@/modules/mods/app/favorites'
import { emitHook } from '@/modules/mods/hooks'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { useLikedSongsStore } from '@/stores/likedSongs'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { shareSong } from '../../songs'
import { afterQuiet, rounds, whileWanted } from '../follow'

const log = createLogger('mods')
const QUIET_MS = 1_000

function tellChanges(): void {
  const tell = afterQuiet(QUIET_MS, () => emitHook('library.changed', {}))
  const listening = listen('playlists-changed', tell.go)
  onScopeDispose(() => { listening.then(stop => stop()).catch(() => {}) })
  listening.catch(error => log.warn('playlist changes cannot be followed:', error))
}

/** 只留要告诉模组的那几样，几百首歌的歌词有好几 MB */
const light = (raw: unknown): TrackInfo => ({ ...normalizeTrack(raw), syncPayload: undefined })

/** 应用只记着收藏的编号，歌名要另外读一次。从读出来的那一刻比起，读出来的那一次不算收藏 */
function tellFavorites(): void {
  const liked = useLikedSongsStore()
  const begin = rounds()
  let before: TrackInfo[] | null = null

  async function look(): Promise<void> {
    const current = begin()
    if (!liked.isReady) await liked.loadLikedPlaylist()
    if (!liked.likedPlaylistId) return
    const now = (await invoke<unknown[]>('get_playlist_tracks', { id: liked.likedPlaylistId })).map(light)
    if (!current()) return
    const changes = before ? favoriteChanges(before, now) : []
    before = now
    changes.forEach(({ song, favorite }) => emitHook('library.favorite', { song: shareSong(song), favorite }))
  }

  const run = () => { look().catch(error => log.warn('favorites could not be read for mods:', error)) }
  const later = afterQuiet(QUIET_MS, run)
  run()
  watch(() => liked.likedTracks.map(({ id }) => id).join('\n'), later.go)
}

export function tellLibrary(): void {
  whileWanted(['library.changed'], tellChanges)
  whileWanted(['library.favorite'], tellFavorites)
}
