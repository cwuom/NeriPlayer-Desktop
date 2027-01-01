import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { USER_PRESET_LIMIT } from '@/modules/audioEffects/model'

const UNDO_MS = 6_000
/** 要先去删掉一个预设才能再试，6 秒不够 */
const RETRY_MS = 60_000

/** 一点就生效、丢掉的东西又补不回来的几个按钮：照旧立刻执行，随后给一次撤销 */
export function useUndoActions() {
  const { t } = useI18n()
  const player = usePlayerStore()
  const settings = useSettingsStore()
  const toast = useToastStore()

  function offerUndo(text: string, undo: () => void, duration = UNDO_MS) {
    toast.show(text, 'info', { duration, action: { label: t('common.undo'), handler: undo } })
  }

  function clearQueue() {
    const undo = player.clearQueue()
    if (undo) offerUndo(t('player.queue_cleared'), undo)
  }

  function deletePreset(id: string) {
    const index = settings.audioEffects.userPresets.findIndex(preset => preset.id === id)
    if (index < 0) return
    const preset = settings.audioEffects.userPresets[index]
    const wasActive = player.audioEffectsProfile.presetId === id
    player.deleteAudioEffectsPreset(id)
    const deleted = t('dsp.preset_deleted', { name: preset.name })
    const sound = JSON.stringify(player.audioEffectsProfile.sound)
    function putBack() {
      const userPresets = [...settings.audioEffects.userPresets]
      // 腾出来的位置已经存了新的，放回去会把最后一个挤掉。撤销还留着，删掉一个就能再试
      if (userPresets.length >= USER_PRESET_LIMIT) {
        offerUndo(`${deleted} · ${t('dsp.preset_limit')}`, putBack, RETRY_MS)
        return
      }
      userPresets.splice(index, 0, preset)
      player.updateAudioEffects({ userPresets })
      // 删除后又调过音效或换过预设，就只把预设放回列表
      if (wasActive && player.audioEffectsProfile.presetId === 'custom'
        && JSON.stringify(player.audioEffectsProfile.sound) === sound) player.updateAudioEffectsProfile({ presetId: id })
    }
    offerUndo(deleted, putBack)
  }

  function resetEffects() {
    const {
      audioEffects, loudnessGainMb, equalizerEnabled, equalizerPresetId, equalizerBands,
      playbackSpeed, playbackPitch, vinylEffectEnabled,
    } = settings
    void player.resetAudioEffects()
    // 播放器跟随设置，写回设置就会重新下发；这期间新存的预设要留下
    offerUndo(t('player.effects_reset'), () => Object.assign(settings, {
      audioEffects: { ...audioEffects, userPresets: settings.audioEffects.userPresets },
      loudnessGainMb, equalizerEnabled, equalizerPresetId, equalizerBands, playbackSpeed, playbackPitch, vinylEffectEnabled,
    }))
  }

  return { clearQueue, deletePreset, resetEffects }
}
