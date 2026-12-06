import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { nextShuffleButtonMode, resolveShuffleButtonMode } from '@/modules/playback/heartbeat'

/** 播放页与迷你播放器共用的随机键：默认 → 随机 → 心动（网易云已登录时）→ 默认 */
export function useShuffleModeButton() {
  const player = usePlayerStore()
  const { t } = useI18n()

  const mode = computed(() => resolveShuffleButtonMode(
    player.shuffleEnabled, player.heartbeatEnabled, player.heartbeatAvailable))
  const label = computed(() => mode.value === 'heartbeat' ? t('player.heartbeat_mode') : t('shortcuts.shuffle'))
  const badge = computed(() => player.heartbeatAvailable && mode.value === 'off')
  const searching = computed(() => mode.value === 'heartbeat' && player.heartbeatSearching)

  function cycle() {
    void player.applyShuffleButtonMode(nextShuffleButtonMode(mode.value, player.heartbeatAvailable))
  }

  return { mode, label, badge, searching, cycle }
}
