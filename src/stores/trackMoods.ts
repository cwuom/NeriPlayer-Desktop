// 逐曲音乐情绪：播放时识别，统计页读取。结论只存在本机，不随云同步
import { defineStore } from 'pinia'
import { shallowRef, watch } from 'vue'
import { useSettingsStore } from '@/stores/settings'
import type { TrackInfo } from '@/types/track'
import { runMoodBackfill } from '@/modules/insight/moodBackfill'
import type { TrackMood } from '@/modules/insight/musicMood'
import {
  analyzeTrackMood,
  backfillTrackMoods,
  fetchTrackMoods,
  lookupTrackMood,
} from '@/modules/insight/trackMoodApi'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const log = createLogger('trackMoods')

export const useTrackMoodsStore = defineStore('trackMoods', () => {
  const settings = useSettingsStore()
  /** 统计页当前显示的歌，键是统计身份键；关闭识别后为空 */
  const moods = shallowRef<Record<string, TrackMood>>({})
  /** 统计页打开时是它的全部歌曲，按收听时长从多到少；关闭后为 null */
  const shownKeys = shallowRef<string[] | null>(null)
  const failedKeys = new Set<string>()
  let reloadSequence = 0
  /** 每次打开统计页只补查一轮：听歌会不断刷新统计，断网时也不该跟着反复询问 */
  let backfilled = false

  async function reload() {
    const request = ++reloadSequence
    const keys = shownKeys.value
    if (!keys?.length || !settings.trackMoodEnabled) {
      moods.value = {}
      return
    }
    try {
      const found = await fetchTrackMoods(keys, settings.trackInsightSource)
      if (request === reloadSequence) moods.value = found
    } catch (error) {
      // 情绪只是统计的补充，读取失败不影响其余统计
      log.warn('track moods not loaded:', summarizeLogError(error))
    }
  }

  const canBackfill = () => shownKeys.value !== null && settings.trackMoodEnabled && settings.trackInsightSource === 'netease'

  async function backfill() {
    if (backfilled || !shownKeys.value?.length || !canBackfill()) return
    backfilled = true
    try {
      await runMoodBackfill({
        keys: () => shownKeys.value ?? [],
        ask: backfillTrackMoods,
        isActive: canBackfill,
        onUpdated: () => void reload(),
        failed: failedKeys,
      })
    } catch (error) {
      log.warn('mood backfill stopped:', summarizeLogError(error))
    }
  }

  function show(keys: string[]) {
    shownKeys.value = keys
  }

  function hide() {
    shownKeys.value = null
    backfilled = false
  }

  watch([shownKeys, () => settings.trackMoodEnabled, () => settings.trackInsightSource], () => {
    void reload()
    void backfill()
  })

  /** 识别正在播放的歌；平台与本地各自成败，失败的那份不留记录，下次播放再试 */
  async function recognize(track: TrackInfo, loadLyrics: () => Promise<string[]>): Promise<void> {
    const attempt = async (name: string, request: () => Promise<boolean>) => {
      try {
        if (await request()) await reload()
      } catch (error) {
        log.warn(`${name} mood recognition failed:`, summarizeLogError(error))
      }
    }
    await Promise.all([
      settings.trackInsightSource === 'netease' ? attempt('platform', () => lookupTrackMood(track)) : null,
      attempt('local', async () => analyzeTrackMood(track, await loadLyrics())),
    ])
  }

  return { moods, show, hide, reload, recognize }
})
