// 自动对齐逐字歌词：有界面在显示歌词、整首歌加载好以后，请后端听一遍，把结果叠到当前歌词上。
// 换歌、换歌词、没有界面显示歌词或关掉功能时停下
import { defineStore } from 'pinia'
import { computed, shallowRef, watch } from 'vue'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useLyricOffsetStore } from '@/stores/lyricOffset'
import { hasWordTimedLyrics } from '@/modules/lyrics/lyricsRequest'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import {
  alignLyrics, forgetLyricAlignment, restoreLyricTimes, stopLyricAlignment,
  type AlignOutcome, type AlignProgress, type WordAlignmentState,
} from '@/modules/neural/wordAlignment'
import type { LyricLine } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import { useNeuralModelsStore } from './models'

const log = createLogger('lyric-align')

/** 快速切歌、歌词接连补全时不必每次都开工 */
const START_DELAY_MS = 300

const IDLE: WordAlignmentState = { kind: 'idle' }

export const useWordAlignmentStore = defineStore('wordAlignment', () => {
  const player = usePlayerStore()
  const settings = useSettingsStore()
  const lyrics = useCurrentLyricsStore()
  const offsets = useLyricOffsetStore()
  const models = useNeuralModelsStore()
  const state = shallowRef<WordAlignmentState>(IDLE)
  let run = 0
  let running = false
  let recalibrating = false
  let startTimer: ReturnType<typeof setTimeout> | null = null

  const enabled = computed(() => settings.lyricWordAlignmentEnabled && models.isInstalled('lyricAlignment'))

  /** 现在可以对齐的歌词；删掉正在播放的歌后队列会先选中下一首，引擎里放的仍是原来那首 */
  const target = computed<LyricLine[] | null>(() => {
    const track = player.currentTrack
    const loaded = !!track && player.hasPlaybackSession && !player.isLoadingAudio
      && player.loadedPlaybackTrackKey === loadedPlaybackTrackKey(track)
    if (!enabled.value || !loaded || !lyrics.inUse || lyrics.loading) return null
    return lyrics.sourceLines.length ? lyrics.sourceLines : null
  })
  const hasLyrics = computed(() => lyrics.sourceLines.length > 0)

  function warn(what: string) {
    return (error: unknown) => log.warn(`${what}:`, summarizeLogError(error))
  }

  /** 接着就开始新的一次时后端会自己停下上一次，再发停止反而可能停错 */
  function cancel(restarting = false) {
    run++
    if (startTimer !== null) clearTimeout(startTimer)
    startTimer = null
    if (!running) return
    running = false
    if (restarting) return
    void stopLyricAlignment().catch(warn('alignment not stopped'))
  }

  function showProgress(progress: AlignProgress) {
    state.value = progress.stage === 'listening'
      ? { kind: 'listening', progress: progress.progress }
      : { kind: 'waiting' }
  }

  function finish(source: LyricLine[], outcome: AlignOutcome) {
    switch (outcome.status) {
      case 'aligned':
        lyrics.applyWordTimes(source, outcome.lines)
        state.value = {
          kind: 'aligned',
          trustedLines: outcome.trustedLines,
          totalLines: outcome.totalLines,
          recalibrated: hasWordTimedLyrics(source),
        }
        break
      case 'stopped':
        state.value = IDLE
        break
      case 'notInstalled':
        state.value = IDLE
        void models.refresh()
        break
      default:
        // 同一首歌换了音源时，上一份音频对出来的时间可能还叠着
        lyrics.applyWordTimes(source, null)
        state.value = { kind: outcome.status }
    }
  }

  async function start(source: LyricLine[], recalibrate: boolean) {
    cancel(true)
    const request = run
    running = true
    recalibrating = recalibrate
    try {
      const outcome = await alignLyrics({
        lines: source,
        generation: player.loadedPlaybackGeneration(),
        lyricOffsetMs: offsets.effectiveOffsetMs(player.currentTrack),
        recalibrate,
      }, progress => { if (request === run) showProgress(progress) })
      if (request === run) finish(source, outcome)
    } catch (error) {
      warn('alignment failed')(error)
      if (request === run) state.value = { kind: 'modelFailed' }
    } finally {
      if (request === run) running = false
    }
  }

  watch(target, (source) => {
    cancel()
    state.value = IDLE
    if (source) startTimer = setTimeout(() => void start(source, false), START_DELAY_MS)
  }, { immediate: true })

  watch(enabled, (on) => { if (!on) lyrics.applyWordTimes(lyrics.sourceLines, null) })

  /** 歌词自带逐字时间时，换成按歌声听出来的 */
  function recalibrate() {
    if (target.value) void start(target.value, true)
  }

  /** 换回歌词自带的逐字时间 */
  function restore() {
    const source = lyrics.sourceLines
    cancel()
    lyrics.applyWordTimes(source, null)
    state.value = { kind: 'nativeTimes' }
    void restoreLyricTimes(source).catch(warn('original times not restored'))
  }

  // 换上对齐结果以后再调偏移，是在它的基础上整体移动；显示着原来的歌词时调的是原来的时间，
  // 按旧偏移存下的结果就不能再用了
  watch(() => {
    const track = player.currentTrack
    return [track?.id, track ? offsets.getUserOffsetMs(track) : 0] as const
  }, ([id, offset], [previousId, previousOffset]) => {
    const source = lyrics.sourceLines
    if (!id || id !== previousId || offset === previousOffset || !source.length || state.value.kind === 'aligned') return
    // 正在算的那一次用的是旧偏移，即使等的时候刚好算完也要重来
    const restart = running
    void forgetLyricAlignment(source, player.loadedPlaybackGeneration())
      .catch(warn('stored alignment not dropped'))
      .then(() => { if ((restart || running) && target.value === source) void start(source, recalibrating) })
  })

  return { state, enabled, hasLyrics, recalibrate, restore }
})
