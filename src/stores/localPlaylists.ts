import { ref, shallowRef } from 'vue'
import { defineStore } from 'pinia'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { orderLocalPlaylists } from '@/modules/library/localPlaylists'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'

const log = createLogger('local-playlists')

/** id 是 64 位整数，用字符串传，避免丢精度 */
export interface LocalPlaylistRecord {
  id: string
  name: string
  track_count: number
  cover_url: string | null
}

/** 几百首歌连同歌词有好几 MB，只留最近打开的几个歌单 */
const REMEMBERED_LISTS = 6

export function displayableCover(url: string): string {
  return url && !/^(https?:|asset:|data:|blob:)/i.test(url) ? convertFileSrc(url) : url
}

/** 本地歌单的名字、封面和曲目数，顺序与音乐库一致；侧栏和首页「继续播放」共用 */
export const useLocalPlaylistsStore = defineStore('localPlaylists', () => {
  const playlists = shallowRef<LocalPlaylistRecord[]>([])
  const loading = ref(false)
  const failed = ref(false)
  const remembered = new Map<string, TrackInfo[]>()
  let request = 0
  let started = false

  /** 已有内容时静默刷新，不闪加载态 */
  async function load() {
    const current = ++request
    loading.value = playlists.value.length === 0
    try {
      const records = await invoke<LocalPlaylistRecord[]>('get_home_local_playlists')
      if (current !== request) return
      playlists.value = orderLocalPlaylists(records)
        .map(playlist => ({ ...playlist, cover_url: displayableCover(playlist.cover_url ?? '') }))
      failed.value = false
    } catch (error) {
      if (current !== request) return
      failed.value = true
      log.error('Load local playlists failed:', error)
    }
    loading.value = false
  }

  async function loadTracks(id: string): Promise<TrackInfo[]> {
    const tracks = (await invoke<unknown[]>('get_playlist_tracks', { id })).map(normalizeTrack)
    remembered.delete(id)
    remembered.set(id, tracks)
    if (remembered.size > REMEMBERED_LISTS) remembered.delete(remembered.keys().next().value!)
    return tracks
  }

  /** 这次运行里打开过的歌单先显示上次的曲目，重读完再换上；不保证是最新的 */
  const rememberedTracks = (id: string): TrackInfo[] | undefined => remembered.get(id)

  /** 歌单改动后自动重读；整个应用只监听一次 */
  async function start() {
    if (started) return
    started = true
    void load()
    try {
      await listen('playlists-changed', () => void load())
    } catch (error) {
      log.error('Listen for playlist changes failed:', error)
    }
  }

  return { playlists, loading, failed, load, loadTracks, rememberedTracks, start }
})
