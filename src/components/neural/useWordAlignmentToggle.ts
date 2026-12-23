// 「自动对齐逐字歌词」的开关：播放页菜单和设置页的行为一样，打开时没有模型就直接下载
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { useSettingsStore } from '@/stores/settings'
import { useNeuralModelsStore } from '@/stores/neural/models'
import { formatStorageSize } from '@/utils/storage'

export function useWordAlignmentToggle() {
  const { t } = useI18n()
  const settings = useSettingsStore()
  const models = useNeuralModelsStore()
  const installed = computed(() => models.isInstalled('lyricAlignment'))
  const hasLeftovers = computed(() => models.hasLeftovers('lyricAlignment'))
  const supported = computed(() => models.support?.available ?? false)
  /** 打开就会下载，没装时把大小说清楚 */
  const description = computed(() => installed.value
    ? t('word_alignment.summary')
    : t('word_alignment.desc', { size: formatStorageSize(models.modelOf('lyricAlignment')?.sizeBytes ?? 0) }))
  /** 模型还没装好，或者刚刚出过错：这时显示下载状态，不显示歌曲的状态 */
  const installing = computed(() =>
    settings.lyricWordAlignmentEnabled && (!installed.value || models.installOf('lyricAlignment').phase !== 'idle'))

  function setEnabled(enabled: boolean) {
    settings.lyricWordAlignmentEnabled = enabled
    if (enabled && !installed.value) void models.install('lyricAlignment')
    if (!enabled && models.isBusy('lyricAlignment')) models.cancel('lyricAlignment')
  }

  return { settings, installed, hasLeftovers, supported, description, installing, setEnabled }
}
