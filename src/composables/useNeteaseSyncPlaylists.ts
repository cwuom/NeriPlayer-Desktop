import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import {
  fetchNeteaseSyncPlaylists,
  isNeteasePlaybackPending,
  isNeteaseSyncLoginRequired,
  neteaseCollectionOutcome,
  neteaseCollectionSong,
  neteaseCollectionTargetId,
  syncSongsToNetease,
  type NeteaseCollectionOutcome,
  type NeteaseRemotePlaylist,
  type NeteaseSyncSong,
} from '@/modules/netease/playlistSync'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const log = createLogger('netease-sync')

export type NeteaseSyncPlaylistsError = 'load_failed' | 'empty' | 'login_required'

/** 当前账号自建的网易云歌单；选择器关掉或重新打开后，只接收最新一次请求的结果 */
export function useNeteaseSyncPlaylists() {
  const playlists = ref<NeteaseRemotePlaylist[]>([])
  const loading = ref(false)
  const error = ref<NeteaseSyncPlaylistsError | null>(null)
  let generation = 0

  async function load() {
    const token = ++generation
    playlists.value = []
    error.value = null
    loading.value = true
    try {
      const list = await fetchNeteaseSyncPlaylists()
      if (token !== generation) return
      playlists.value = list
      if (list.length === 0) error.value = 'empty'
    } catch (e) {
      if (token !== generation) return
      log.warn('netease sync playlists failed:', summarizeLogError(e))
      error.value = isNeteaseSyncLoginRequired(e) ? 'login_required' : 'load_failed'
    } finally {
      if (token === generation) loading.value = false
    }
  }

  function cancel() {
    generation += 1
    loading.value = false
  }

  return { playlists, loading, error, load, cancel }
}

const COLLECTION_KEYS: Record<NeteaseCollectionOutcome, string> = {
  added: 'player.netease_playlist_added',
  existing: 'player.netease_playlist_existing',
  failed: 'player.netease_playlist_failed',
}

// 播放页的选择子视图关掉后写入仍在进行；同一时间只提交一首，避免连点写两次
const collecting = ref(false)

/** 把正在播放的歌收藏到网易云歌单（对齐 Android NowPlayingNeteasePlaylistOwner.select） */
export function useNeteasePlaylistCollection() {
  const toast = useToastStore()
  const player = usePlayerStore()
  const { t } = useI18n()
  const playback = computed(() => ({
    audioInfo: player.audioInfo,
    trackKey: player.loadedPlaybackTrackKey,
    loading: player.isLoadingAudio,
  }))
  /** 可以收藏的正在播放的网易云歌曲；选中的曲目还没装载自己的音频时为 null */
  const currentSong = computed(() => neteaseCollectionSong(player.currentTrack, playback.value))
  /** 选中曲目的网易云 id，不看音频是否装载好，只用来判断是否切了歌 */
  const selectedId = computed(() => neteaseCollectionTargetId(player.currentTrack))
  /** 选中曲目的音频还在装载（含断流重载），这期间既不能提交，也不能断定换了源 */
  const audioPending = computed(() => isNeteasePlaybackPending(player.currentTrack, playback.value))

  async function submit(playlist: NeteaseRemotePlaylist, song: NeteaseSyncSong) {
    const params = { name: playlist.name }
    try {
      const outcome = neteaseCollectionOutcome(await syncSongsToNetease([song], playlist.id))
      const text = t(COLLECTION_KEYS[outcome], params)
      if (outcome === 'failed') toast.error(text)
      else toast.success(text)
    } catch (e) {
      log.warn('netease playlist collection failed:', summarizeLogError(e))
      toast.error(t('player.netease_playlist_failed', params))
    }
  }

  /** 提交已受理时返回 true，调用方据此收起面板 */
  function collect(playlist: NeteaseRemotePlaylist, song: NeteaseSyncSong): boolean {
    if (collecting.value) return false
    collecting.value = true
    toast.show(t('player.netease_playlist_adding', { name: playlist.name }))
    void submit(playlist, song).finally(() => { collecting.value = false })
    return true
  }

  return { collecting, collect, currentSong, selectedId, audioPending }
}
