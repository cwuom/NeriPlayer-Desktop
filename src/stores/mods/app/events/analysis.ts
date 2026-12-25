// 应用认出的节拍、情绪和标签说给模组听。结论可能放了一会儿才有，变了就再说一次
import { watch } from 'vue'
import { fetchSongAnalysis } from '@/modules/insight/trackMoodApi'
import { emitHook } from '@/modules/mods/hooks'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useTrackMoodsStore } from '@/stores/trackMoods'
import { createLogger } from '@/utils/logger'
import { shareSong } from '../../songs'
import { listenersOf, rounds, whileWanted } from '../follow'

const HOOK = 'audio.analysis'
const log = createLogger('mods')

function followAnalysis(): void {
  const player = usePlayerStore()
  const settings = useSettingsStore()
  const moods = useTrackMoodsStore()
  const begin = rounds()
  let told = ''

  async function look(): Promise<void> {
    const still = begin()
    const song = player.currentTrack
    if (!song || !player.isPlaying || !settings.trackMoodEnabled) return
    const analysis = await fetchSongAnalysis(song, settings.trackInsightSource)
    const now = `${listenersOf(HOOK)}|${song.id}|${JSON.stringify(analysis)}`
    if (!analysis || !still() || now === told) return
    told = now
    // 电脑上不找高潮的位置
    emitHook(HOOK, { song: shareSong(song), climaxes: [], ...analysis })
  }

  watch([
    () => player.currentTrack?.id, () => player.isPlaying, () => moods.learned, () => settings.trackMoodEnabled, () => settings.trackInsightSource,
    () => listenersOf(HOOK),
  ], () => { look().catch(error => log.warn('the analysis of the song was not read:', error)) }, { immediate: true })
}

export const tellAnalysis = (): void => whileWanted([HOOK], followAnalysis)
