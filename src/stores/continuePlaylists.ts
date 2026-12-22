import { computed, ref, shallowRef } from 'vue'
import { defineStore } from 'pinia'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { normalizeContinuePlaylists, type ContinuePlaylist } from '@/modules/library/homeContinue'
import { useSettingsStore } from '@/stores/settings'
import { createLogger } from '@/utils/logger'

const log = createLogger('continue-playlists')
const RECENT_LIMIT = 12
const isDisplayableUrl = (url: string) => /^(https?:|asset:|data:|blob:)/i.test(url)

/** 最近打开过的歌单，跨平台、含本地；侧栏常驻显示 */
export const useContinuePlaylistsStore = defineStore('continuePlaylists', () => {
  const settings = useSettingsStore()
  const playlists = shallowRef<ContinuePlaylist[]>([])
  const loading = ref(false)
  const failed = ref(false)
  let request = 0
  let started = false

  const visible = computed(() => playlists.value.filter(playlist =>
    settings.internationalizationEnabled || playlist.source.toLowerCase() !== 'youtubemusic').slice(0, RECENT_LIMIT))

  /** 已有内容时静默刷新，不闪加载态 */
  async function load() {
    const current = ++request
    loading.value = playlists.value.length === 0
    failed.value = false
    const [usage, local] = await Promise.allSettled([
      invoke<unknown>('get_playlist_usage_stats'),
      invoke<unknown>('get_home_local_playlists'),
    ])
    if (current !== request) return
    loading.value = false
    if (local.status === 'rejected') {
      failed.value = true
      log.error('Load local continue playlists failed:', local.reason)
    }
    if (usage.status === 'rejected') {
      failed.value = true
      log.error('Load continue playlists failed:', usage.reason)
      return
    }
    playlists.value = normalizeContinuePlaylists(usage.value, local.status === 'fulfilled' ? local.value : []).map(playlist => ({
      ...playlist,
      coverUrl: playlist.coverUrl && !isDisplayableUrl(playlist.coverUrl) ? convertFileSrc(playlist.coverUrl) : playlist.coverUrl,
    }))
  }

  /** 歌单改动、打开记录变化后自动重读；整个应用只监听一次 */
  async function start() {
    if (started) return
    started = true
    void load()
    try {
      await Promise.all(['playlists-changed', 'playlist-usage-changed'].map(event => listen(event, () => void load())))
    } catch (error) {
      log.error('Listen for playlist changes failed:', error)
    }
  }

  return { playlists: visible, loading, failed, load, start }
})
