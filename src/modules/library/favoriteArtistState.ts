import { onUnmounted, ref, watch, type ComputedRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type { ModFavoriteSource } from '@/modules/mods/source/favorites'
import { favoriteKey, parseFavoritePlaylists, type ArtistFavoriteSource } from './favoriteArtists'

export interface ArtistFavoriteInput {
  /** 模组音源的歌单、专辑和歌手也存成同一种收藏 */
  source: ArtistFavoriteSource | ModFavoriteSource
  id: string
  name: string
  coverUrl: string
  trackCount: number
  browseId?: string
  subtitle?: string
}

const keyOf = ({ source, id, browseId = '' }: ArtistFavoriteInput) => favoriteKey({ source, id, browseId })

export function useArtistFavorite(artist: ComputedRef<ArtistFavoriteInput>) {
  const following = ref(false)
  const changing = ref(false)
  let version = 0
  let unmounted = false
  let unlisten: UnlistenFn | undefined

  async function refresh() {
    const request = ++version
    const current = keyOf(artist.value)
    const favorites = parseFavoritePlaylists(await invoke('list_favorite_playlists'))
    if (unmounted || request !== version) return
    following.value = favorites.some(favorite => favoriteKey(favorite) === current)
  }

  async function toggle() {
    if (changing.value || !artist.value.name) return
    changing.value = true
    const identity = `${artist.value.source}:${artist.value.browseId || artist.value.id}`
    try {
      const value = await invoke<boolean>('set_artist_favorite', { artist: artist.value, following: !following.value })
      if (`${artist.value.source}:${artist.value.browseId || artist.value.id}` === identity) following.value = value
    } finally {
      changing.value = false
    }
  }

  watch(() => `${artist.value.source}:${artist.value.browseId || artist.value.id}`, () => {
    following.value = false
    void refresh().catch(() => {})
  }, { immediate: true })
  void listen('playlists-changed', () => { void refresh().catch(() => {}) }).then(stop => {
    if (unmounted) stop()
    else unlisten = stop
  }).catch(() => {})
  onUnmounted(() => { unmounted = true; version++; unlisten?.() })

  return { following, changing, toggle }
}
