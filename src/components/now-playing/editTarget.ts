import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { trackSwitchCounter } from '@/stores/player/trackSwitches'
import { useToastStore } from '@/stores/toast'

/**
 * 编辑类子视图不会随切歌关闭，表单里还是打开时那一首的内容：
 * 打开时记下是哪一首，期间换过歌就不写入，否则会改到正在播放的另一首上
 */
export function useEditTarget() {
  const trackSwitches = trackSwitchCounter(usePlayerStore())
  const toast = useToastStore()
  const { t } = useI18n()
  let openedAt = trackSwitches.value

  function lockEditTarget() {
    openedAt = trackSwitches.value
  }

  /** 换过歌时给出提示并返回 true；视图和已输入的内容都留着，用户可以复制走 */
  function editTargetChanged(): boolean {
    if (openedAt === trackSwitches.value) return false
    toast.error(t('player.edit_track_changed'))
    return true
  }

  return { lockEditTarget, editTargetChanged }
}
