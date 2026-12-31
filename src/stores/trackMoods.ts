// 逐曲音乐情绪：播放时识别，统计页读取。结论跟着收听统计同步
import { listen } from '@tauri-apps/api/event'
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
  stopMoodAnalysis,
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
  /** 每认出一首歌就加一，和统计页开没开无关 */
  const learned = shallowRef(0)
  let reloadSequence = 0
  /** 每次打开统计页只补查一轮：听歌会不断刷新统计，断网时也不该跟着反复询问 */
  let backfilled = false
  /** 离开统计页就换一次，上次打开时留下的补查据此停下 */
  let visit = 0
  let backfillRun: Promise<void> = Promise.resolve()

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

  function refresh() {
    learned.value++
    return reload()
  }

  const canBackfill = () => shownKeys.value !== null && settings.trackMoodEnabled && settings.trackInsightSource === 'netease'

  function backfill() {
    if (backfilled || !shownKeys.value?.length || !canBackfill()) return
    backfilled = true
    backfillRun = backfillVisit(visit, backfillRun)
  }

  /** 上一轮可能还有一批没问完，等它结束再开始，免得同一首歌问两遍 */
  async function backfillVisit(current: number, previous: Promise<void>) {
    await previous
    try {
      await runMoodBackfill({
        keys: () => shownKeys.value ?? [],
        ask: backfillTrackMoods,
        isActive: () => current === visit && canBackfill(),
        onUpdated: () => void reload(),
      })
    } catch (error) {
      log.warn('mood backfill stopped:', summarizeLogError(error))
    }
  }

  /** 听歌时统计每隔一会儿重读一次，多半只是排序变了；歌没变就不用重新读取情绪 */
  function show(keys: string[]) {
    const shown = new Set(shownKeys.value)
    if (shownKeys.value && keys.length === shown.size && keys.every(key => shown.has(key))) return
    shownKeys.value = keys
  }

  function hide() {
    shownKeys.value = null
    backfilled = false
    visit++
  }

  watch([shownKeys, () => settings.trackMoodEnabled, () => settings.trackInsightSource], () => {
    void reload()
    backfill()
  })

  watch(() => settings.trackMoodEnabled, enabled => {
    if (enabled) return
    stopMoodAnalysis().catch(error => log.warn('mood analysis not stopped:', summarizeLogError(error)))
  })

  /**
   * 识别正在播放的歌；平台与本地各自成败，失败的那份不留记录，下次播放再试。
   * generation 是这首歌的播放代际，等歌词时换了歌就不再分析
   */
  async function recognize(track: TrackInfo, generation: number, loadLyrics: () => Promise<string[]>): Promise<void> {
    const attempt = async (name: string, request: () => Promise<boolean>) => {
      try {
        if (await request()) await refresh()
      } catch (error) {
        log.warn(`${name} mood recognition failed:`, summarizeLogError(error))
      }
    }
    await Promise.all([
      settings.trackInsightSource === 'netease' ? attempt('platform', () => lookupTrackMood(track)) : null,
      attempt('local', async () => analyzeTrackMood(track, await loadLyrics(), generation)),
    ])
  }

  // 同步带来了其他设备认出的情绪。歌没变时统计刷新不会重读情绪，要单独通知
  void listen('track-moods-changed', () => void refresh())
    .catch(error => log.warn('listen track-moods-changed failed:', summarizeLogError(error)))

  return { moods, learned, show, hide, reload, recognize }
})
