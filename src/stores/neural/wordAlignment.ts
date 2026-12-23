// 自动对齐逐字歌词：有界面在显示歌词时，请后端听一遍正在播放的歌，把结果叠到当前歌词上。
// 换歌、换歌词、没有界面显示歌词或关掉功能时停下
import { defineStore } from 'pinia'
import { computed, shallowRef, watch } from 'vue'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useLyricOffsetStore } from '@/stores/lyricOffset'
import { hasWordTimedLyrics } from '@/modules/lyrics/lyricsRequest'
import { lowestQualityUrls } from '@/modules/neural/lowestQuality'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import {
  alignLyrics, forgetLyricAlignment, offerAlignmentAudio, restoreLyricTimes, stopLyricAlignment,
  type AlignOutcome, type AlignProgress, type WordAlignmentState,
} from '@/modules/neural/wordAlignment'
import type { LyricLine } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import { useNeuralModelsStore } from './models'

const log = createLogger('lyric-align')

/** 快速切歌、歌词接连补全时不必每次都开工 */
const START_DELAY_MS = 300
/** 歌还没缓存完时先等一会再另取低音质：很快切走的歌不用取，播放器也能先缓冲好开头 */
const COPY_DELAY_MS = 1000

const IDLE: WordAlignmentState = { kind: 'idle' }

interface SongOffset {
  id: string
  effective: number
  /** 只给这首歌调的那部分 */
  user: number
  /** 另一部分是哪个歌词来源的默认偏移 */
  defaultFrom: string | null
}

/** 用户调了这首歌的偏移，或者它用着的那个来源的默认偏移。刚认出歌词来自哪里时偏移也会变，那不是调整 */
function isOffsetAdjusted(now: SongOffset | null, before: SongOffset | null): boolean {
  if (!now || now.id !== before?.id || now.effective === before.effective) return false
  return now.user !== before.user || now.defaultFrom === before.defaultFrom
}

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
  let copyTimer: ReturnType<typeof setTimeout> | null = null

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
    if (copyTimer !== null) clearTimeout(copyTimer)
    copyTimer = null
    if (!running) return
    running = false
    if (restarting) return
    void stopLyricAlignment().catch(warn('alignment not stopped'))
  }

  async function offerCopy(request: number, generation: number) {
    const track = player.currentTrack
    if (request !== run || state.value.kind !== 'waiting' || !track) return
    const playing = { source: player.audioInfo?.source, biliVideo: player.currentBiliVideoSkipTarget }
    const urls = await lowestQualityUrls(track, playing, player.playbackSourceSettings())
    if (request === run && urls.length) await offerAlignmentAudio(generation, urls)
  }

  function showProgress(progress: AlignProgress, generation: number) {
    if (progress.stage === 'listening') {
      state.value = { kind: 'listening', progress: progress.progress }
      return
    }
    if (progress.stage === 'waitingForCache') {
      state.value = { kind: 'metered' }
      return
    }
    state.value = { kind: 'waiting' }
    const request = run
    // 每次只给一回：另取的那份读不了时会再等一次，这时只能等缓存完整
    copyTimer ??= setTimeout(() => {
      void offerCopy(request, generation).catch(warn('low quality copy not found'))
    }, COPY_DELAY_MS)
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
    const generation = player.loadedPlaybackGeneration()
    try {
      const outcome = await alignLyrics({
        lines: source,
        generation,
        lyricOffsetMs: offsets.effectiveOffsetMs(player.currentTrack),
        recalibrate,
      }, progress => { if (request === run) showProgress(progress, generation) })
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

  function currentOffset(): SongOffset | null {
    const track = player.currentTrack
    if (!track) return null
    return {
      id: track.id,
      effective: offsets.effectiveOffsetMs(track),
      user: offsets.getUserOffsetMs(track),
      defaultFrom: offsets.offsetSourceFor(track),
    }
  }

  // 换上对齐结果以后再调偏移，是在它的基础上整体移动；显示着原来的歌词时调的是原来的时间，
  // 按旧偏移存下的结果就不能再用了
  watch(currentOffset, (offset, previous) => {
    const source = lyrics.sourceLines
    if (!isOffsetAdjusted(offset, previous) || !source.length || state.value.kind === 'aligned') return
    // 正在算的那一次用的是旧偏移，即使等的时候刚好算完也要重来
    const restart = running
    void forgetLyricAlignment(source, player.loadedPlaybackGeneration())
      .catch(warn('stored alignment not dropped'))
      .then(() => { if ((restart || running) && target.value === source) void start(source, recalibrating) })
  })

  return { state, enabled, hasLyrics, recalibrate, restore }
})
