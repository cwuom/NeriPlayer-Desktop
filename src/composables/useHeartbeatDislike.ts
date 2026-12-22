import { useI18n } from 'vue-i18n'
import { useAuthStore } from '@/stores/auth'
import { useDislikedSongsStore } from '@/stores/heartbeat/dislikedSongs'
import { useToastStore } from '@/stores/toast'
import { heartbeatSongId } from '@/modules/playback/heartbeat'
import type { TrackInfo } from '@/types/track'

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

  function toggleDislike(track: TrackInfo) {
    const marked = disliked.toggle(track)
    useToastStore().show(t(marked ? 'player.heartbeat_dislike_added' : 'player.heartbeat_dislike_removed'))
  }

  return { canDislike, dislikeLabel, toggleDislike, isDisliked: disliked.isDisliked }
}
