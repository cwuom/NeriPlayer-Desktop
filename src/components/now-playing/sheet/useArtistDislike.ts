import { computed, ref, shallowRef } from 'vue'
import { useI18n } from 'vue-i18n'
import { useDislikedArtistsStore } from '@/stores/heartbeat/dislikedArtists'
import { useToastStore } from '@/stores/toast'
import {
  neteaseNameOnlyArtistsOfSong, neteaseSongArtists, neteaseSongOfDetail, type NeteaseArtistLink,
} from '@/modules/library/artistNavigation'
import { dislikeArtistChoices, type DislikeArtistChoice } from '@/modules/netease/dislikedArtists'
import { heartbeatSongId } from '@/modules/playback/heartbeat'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import type { TrackInfo } from '@/types/track'
import { useHeartbeatDislike } from '@/composables/useHeartbeatDislike'

const log = createLogger('disliked-artists')

/** 查歌手 id 最多等这么久，超时按名字标记，不让点击一直没有反应 */
export const ARTIST_LOOKUP_TIMEOUT_MS = 4000

/** 歌手名改过的歌按改之前的名字建键，另一台设备上的同一首歌才认得出来 */
function originalArtist(track: TrackInfo): string {
  const original = track.syncPayload?.originalArtist ?? track.syncPayload?.original_artist
  return typeof original === 'string' && original.trim() ? original : track.artist
}

/**
 * 「不喜欢这位歌手」入口，出现条件和「不喜欢这首歌」相同。
 *
 * 桌面曲目只存歌手名，不存歌手 id。打开菜单时按歌曲详情查一次 id，标记写 id 键；
 * 查不到就写名字键，Android 匹配时两种键都认
 */
export function useArtistDislike(
  currentTrack: () => TrackInfo | null,
  loadSongDetail: (songId: number) => Promise<unknown>,
) {
  const { t } = useI18n()
  const store = useDislikedArtistsStore()
  const toast = useToastStore()
  const { canDislike } = useHeartbeatDislike()

  const target = computed(() => {
    const track = currentTrack()
    return canDislike(track) ? track : null
  })
  const lookup = shallowRef<{ trackId: string; artists: NeteaseArtistLink[]; nameOnly: string[] } | null>(null)
  let pending: { trackId: string; done: Promise<void> } | null = null

  const choices = computed<DislikeArtistChoice[]>(() => {
    const track = target.value
    if (!track) return []
    const found = lookup.value?.trackId === track.id ? lookup.value : null
    return dislikeArtistChoices(originalArtist(track), found?.artists ?? [], found?.nameOnly)
  })
  const marked = computed(() => choices.value.filter(store.isDisliked))

  async function lookUpArtists(trackId: string, songId: number) {
    let timer: ReturnType<typeof setTimeout> | undefined
    const timeout = new Promise<null>(resolve => { timer = setTimeout(() => resolve(null), ARTIST_LOOKUP_TIMEOUT_MS) })
    try {
      const detail = await Promise.race([loadSongDetail(songId), timeout])
      const artists = neteaseSongArtists(detail, songId)
      // 查不到不记下来，下次打开菜单再查
      if (artists.length && target.value?.id === trackId) {
        lookup.value = { trackId, artists, nameOnly: neteaseNameOnlyArtistsOfSong(neteaseSongOfDetail(detail, songId)) }
      }
    } catch (error) {
      log.warn('look up song artists failed:', summarizeLogError(error))
    } finally {
      clearTimeout(timer)
      if (pending?.trackId === trackId) pending = null
    }
  }

  function resolveArtists(): Promise<void> {
    const track = target.value
    const songId = heartbeatSongId(track)
    if (!track || songId === null || lookup.value?.trackId === track.id) return Promise.resolve()
    if (pending?.trackId !== track.id) pending = { trackId: track.id, done: lookUpArtists(track.id, songId) }
    return pending.done
  }

  const busy = ref(false)

  async function toggle(choice: DislikeArtistChoice) {
    if (busy.value) return
    busy.value = true
    try {
      const disliked = await store.toggle(choice)
      toast.show(t(disliked ? 'player.heartbeat_dislike_artist_added' : 'player.heartbeat_dislike_artist_removed', { name: choice.name }))
    } catch (error) {
      log.warn('toggle artist dislike failed:', summarizeLogError(error))
      toast.error(t('player.heartbeat_dislike_artist_failed'))
    } finally {
      busy.value = false
    }
  }

  const waiting = ref(false)

  /** 只有一位歌手时直接切换；有多位时打开选择面板，免得屏蔽一位连带另一位的全部作品 */
  async function activate(openPicker: () => void) {
    const trackId = target.value?.id
    if (!trackId || waiting.value) return
    waiting.value = true
    try {
      await resolveArtists()
    } finally {
      waiting.value = false
    }
    if (target.value?.id !== trackId) return
    if (choices.value.length > 1) openPicker()
    else if (choices.value.length === 1) await toggle(choices.value[0])
  }

  return { choices, marked, waiting, isMarked: store.isDisliked, resolveArtists, toggle, activate }
}
