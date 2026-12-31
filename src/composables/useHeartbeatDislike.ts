import { useI18n } from 'vue-i18n'
import { useAuthStore } from '@/stores/auth'
import { useDislikedSongsStore } from '@/stores/heartbeat/dislikedSongs'
import { useToastStore } from '@/stores/toast'
import { heartbeatSongId } from '@/modules/playback/heartbeat'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import type { TrackInfo } from '@/types/track'

const log = createLogger('disliked-songs')

/** 「不喜欢这首歌」入口：只对网易云歌曲、且能用心动模式（已登录）时出现，名单只影响心动推荐 */
export function useHeartbeatDislike() {
  const { t } = useI18n()
  const auth = useAuthStore()
  const disliked = useDislikedSongsStore()

  function canDislike(track: TrackInfo | null | undefined): track is TrackInfo {
    return auth.netease.loggedIn && heartbeatSongId(track) !== null
  }

  function dislikeLabel(track: TrackInfo): string {
    return t(disliked.isDisliked(track) ? 'player.heartbeat_dislike_marked' : 'player.heartbeat_dislike_action')
  }

  async function toggleDislike(track: TrackInfo) {
    const toast = useToastStore()
    try {
      const marked = await disliked.toggle(track)
      toast.show(t(marked ? 'player.heartbeat_dislike_added' : 'player.heartbeat_dislike_removed'))
    } catch (error) {
      log.warn('toggle song dislike failed:', summarizeLogError(error))
      toast.error(t('player.heartbeat_dislike_artist_failed'))
    }
  }

  return { canDislike, dislikeLabel, toggleDislike, isDisliked: disliked.isDisliked }
}
