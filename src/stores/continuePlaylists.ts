import { computed, shallowRef } from 'vue'
import { defineStore } from 'pinia'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { normalizeContinuePlaylists } from '@/modules/library/homeContinue'
import { displayableCover, useLocalPlaylistsStore } from '@/stores/localPlaylists'
import { useSettingsStore } from '@/stores/settings'
import { createLogger } from '@/utils/logger'

const log = createLogger('continue-playlists')
const RECENT_LIMIT = 12

/** 最近打开过的歌单，跨平台、含本地；首页「继续播放」显示 */
export const useContinuePlaylistsStore = defineStore('continuePlaylists', () => {
  const settings = useSettingsStore()
  const local = useLocalPlaylistsStore()
  const usage = shallowRef<unknown>([])
  let request = 0
  let started = false

  const playlists = computed(() => normalizeContinuePlaylists(usage.value, local.playlists)
    .filter(playlist => settings.internationalizationEnabled || playlist.source.toLowerCase() !== 'youtubemusic')
    .slice(0, RECENT_LIMIT)
    .map(playlist => ({ ...playlist, coverUrl: displayableCover(playlist.coverUrl) })))

  /** 读不到时保留上一次的内容 */
  async function loadUsage() {
    const current = ++request
    try {
      const next = await invoke<unknown>('get_playlist_usage_stats')
      if (current === request) usage.value = next
    } catch (error) {
      log.error('Load continue playlists failed:', error)
    }
  }

  async function load() {
    await Promise.all([loadUsage(), local.load()])
  }

  /** 打开记录变化、同步写回后自动重读；整个应用只监听一次 */
  async function start() {
    if (started) return
    started = true
    void loadUsage()
    void local.start()
    try {
      await Promise.all(['playlists-changed', 'playlist-usage-changed'].map(event => listen(event, () => void loadUsage())))
    } catch (error) {
      log.error('Listen for playlist changes failed:', error)
    }
  }

  return { playlists, load, start }
})
