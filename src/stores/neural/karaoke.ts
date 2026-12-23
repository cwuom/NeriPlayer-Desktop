// 卡拉 OK：开关只在本次运行有效，避免下次打开应用时人声莫名消失；响度、模型和性能模式存在设置里
import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { useSettingsStore } from '@/stores/settings'
import {
  configureKaraoke, getKaraokeStatus, isOriginalMix, KARAOKE_PRESETS, karaokePresetOf, normalizeKaraokeSettings,
  setKaraokeLevels, type KaraokePresetId, type KaraokeSettings, type KaraokeStatus,
} from '@/modules/neural/karaoke'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import { useNeuralModelsStore } from './models'

const log = createLogger('karaoke')
const STATUS_POLL_MS = 1_000

export const useKaraokeStore = defineStore('karaoke', () => {
  const settings = useSettingsStore()
  const models = useNeuralModelsStore()
  const enabled = ref(false)
  const status = shallowRef<KaraokeStatus | null>(null)
  let touched = false
  let watchers = 0
  let pollTimer: ReturnType<typeof setTimeout> | null = null

  /** 选中的模型没装时后端会用另一个，所以装了任意一个就能用 */
  const ready = computed(() => models.isInstalled('vocalStandard') || models.isInstalled('vocalUltra'))
  const supported = computed(() => models.support?.available ?? false)
  const preset = computed(() => karaokePresetOf(settings.karaoke))
  /** 真的需要分离：两路都是原始响度时不占处理器 */
  const separating = computed(() => enabled.value && !isOriginalMix(settings.karaoke))

  function report(what: string) {
    return (error: unknown) => log.warn(`${what}:`, summarizeLogError(error))
  }

  /** 上一次还没返回时只记下还要再来一次，结束后按最新的设置补上：不会乱序，拖动滑块时也不会堆积 */
  function latestOnly(what: string, send: (outdated: () => boolean) => Promise<void>) {
    let sending = false
    let pending = false
    return async () => {
      pending = true
      if (sending) return
      sending = true
      while (pending) {
        pending = false
        await send(() => pending).catch(report(what))
      }
      sending = false
    }
  }

  const configure = latestOnly('not configured', async (outdated) => {
    const { tier, mode } = settings.karaoke
    const next = await configureKaraoke({ enabled: separating.value, tier, mode })
    if (!outdated()) status.value = next
  })
  const sendLevels = latestOnly('levels not applied', () => setKaraokeLevels(settings.karaoke))

  watch(() => [settings.karaoke.vocalLevel, settings.karaoke.accompanimentLevel] as const, () => {
    if (enabled.value) void sendLevels()
  })
  watch(() => [separating.value, settings.karaoke.tier, settings.karaoke.mode] as const, ([active], [wasActive]) => {
    if (active || wasActive) void configure()
  })

  // 也可能是推理运行库坏了，那样整个功能都用不了
  watch(() => status.value?.blocked, (blocked) => { if (blocked === 'loadFailed') void models.refresh() })

  function setEnabled(next: boolean) {
    touched = true
    if (enabled.value === next) return
    // 先送响度再打开，免得一开始用的是上次留下的响度
    if (next) void sendLevels()
    enabled.value = next
  }

  function update(change: Partial<KaraokeSettings>) {
    settings.karaoke = normalizeKaraokeSettings({ ...settings.karaoke, ...change })
  }

  function applyPreset(id: KaraokePresetId) {
    const { vocalLevel, accompanimentLevel } = KARAOKE_PRESETS.find(entry => entry.id === id) ?? KARAOKE_PRESETS[0]
    update({ vocalLevel, accompanimentLevel })
  }

  async function poll() {
    if (pollTimer !== null) clearTimeout(pollTimer)
    pollTimer = null
    if (separating.value) {
      try {
        const next = await getKaraokeStatus()
        if (separating.value) status.value = next
      } catch (error) {
        report('status unavailable')(error)
      }
    }
    if (watchers > 0 && pollTimer === null) pollTimer = setTimeout(() => void poll(), STATUS_POLL_MS)
  }

  /** 面板打开期间每秒刷新状态；返回的函数在面板关闭时调用 */
  function watchStatus(): () => void {
    watchers++
    if (watchers === 1) void poll()
    let released = false
    return () => {
      if (released) return
      released = true
      watchers--
      if (watchers > 0 || pollTimer === null) return
      clearTimeout(pollTimer)
      pollTimer = null
    }
  }

  // 轻量模式会重建页面而后端照常运行，开着的要接着显示为开
  void getKaraokeStatus().then((current) => {
    if (touched || current.phase === 'off') return
    status.value = current
    enabled.value = true
  }).catch(report('status unavailable'))

  return {
    enabled, status, ready, supported, preset, separating,
    setEnabled, update, applyPreset, watchStatus,
  }
})
