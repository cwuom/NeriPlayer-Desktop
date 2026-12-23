// 自动对齐逐字歌词：有界面在显示歌词时，请后端听一遍正在播放的歌，把结果叠到当前歌词上。
// 换歌、换歌词、没有界面显示歌词或关掉功能时停下
import { defineStore } from 'pinia'
import { computed, shallowRef, watch } from 'vue'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useLyricOffsetStore } from '@/stores/lyricOffset'
import { hasWordTimedLyrics } from '@/modules/lyrics/lyricsRequest'
import { lowestQualityUrls, recordingId } from '@/modules/neural/lowestQuality'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import {
  alignLyrics, forgetLyricAlignment, offerAlignmentAudio, restoreLyricTimes, stopLyricAlignment,
  type AlignOutcome, type AlignProgress, type SongIdentity, type WordAlignmentState,
} from '@/modules/neural/wordAlignment'
import type { LyricLine, TrackInfo } from '@/types/track'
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

/** 用户调了这首歌的偏移，或者它用着的那个来源的默认偏移；`source` 是歌词换了来源，默认偏移跟着变，那不是调整 */
function offsetChange(now: SongOffset | null, before: SongOffset | null): 'adjusted' | 'source' | null {
  if (!now || now.id !== before?.id || now.effective === before.effective) return null
  return now.user !== before.user || now.defaultFrom === before.defaultFrom ? 'adjusted' : 'source'
}

interface Job {
  source: LyricLine[]
  recalibrate: boolean
}

export const useWordAlignmentStore = defineStore('wordAlignment', () => {
  const player = usePlayerStore()
  const settings = useSettingsStore()
  const lyrics = useCurrentLyricsStore()
  const offsets = useLyricOffsetStore()
  const models = useNeuralModelsStore()
  const state = shallowRef<WordAlignmentState>(IDLE)
  let run = 0
  /** 后端还没答复 */
  let running = false
  /** 这份歌词最近的一次 */
  let job: Job | null = null
  /** 它还没做完：等着开始、正在算，或者等着重来 */
  let unfinished = false
  let copyAsked = false
  /** 叠在歌词上的时间是听哪份录音得来的 */
  let heard: string | null = null
  let startTimer: ReturnType<typeof setTimeout> | null = null
  let copyTimer: ReturnType<typeof setTimeout> | null = null

  const enabled = computed(() => settings.lyricWordAlignmentEnabled
    && !!models.support?.available && models.isInstalled('lyricAlignment'))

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

  function playing() {
    return { source: player.audioInfo?.source, biliVideo: player.currentBiliVideoSkipTarget }
  }

  function identityOf(track: TrackInfo | null): SongIdentity {
    return track
      ? { recording: recordingId(track, playing()), offsetSource: offsets.offsetSourceFor(track) }
      : { recording: null, offsetSource: null }
  }

  /** 接着就开始新的一次时后端会自己停下上一次，再发停止反而可能停错 */
  function cancel(restarting = false) {
    run++
    job = null
    unfinished = false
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
    const isWanted = () => request === run && state.value.kind === 'waiting'
    if (!isWanted() || !track) return
    const refresh = copyAsked
    copyAsked = true
    const urls = await lowestQualityUrls(track, playing(), player.playbackSourceSettings(), { refresh, isWanted })
      .catch((error: unknown) => {
        warn('low quality copy not found')(error)
        return null
      })
    if (isWanted()) await offerAlignmentAudio(generation, urls)
  }

  function showProgress(progress: AlignProgress, generation: number) {
    if (progress.stage === 'listening') {
      state.value = { kind: 'listening', progress: progress.progress }
      return
    }
    state.value = { kind: progress.stage === 'metered' ? 'metered' : 'waiting' }
    if (progress.stage !== 'needsCopy') return
    const request = run
    if (copyTimer !== null) clearTimeout(copyTimer)
    copyTimer = setTimeout(() => {
      void offerCopy(request, generation).catch(warn('low quality copy not offered'))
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

  /** 只换音质时时间照样对得上，换了音源就不能再叠着上一份的 */
  function dropTimesOfAnotherRecording(source: LyricLine[], recording: string) {
    if (heard !== null && heard !== recording) lyrics.applyWordTimes(source, null)
    heard = recording
  }

  async function start(next: Job) {
    const { source, recalibrate } = next
    cancel(true)
    const request = run
    job = next
    unfinished = true
    running = true
    copyAsked = false
    const track = player.currentTrack
    const generation = player.loadedPlaybackGeneration()
    const song = identityOf(track)
    dropTimesOfAnotherRecording(source, song.recording ?? `${player.audioInfo?.source}:${track?.id}`)
    try {
      const outcome = await alignLyrics({
        lines: source,
        song,
        generation,
        lyricOffsetMs: offsets.effectiveOffsetMs(track),
        recalibrate,
      }, progress => { if (request === run) showProgress(progress, generation) })
      if (request === run) finish(source, outcome)
    } catch (error) {
      warn('alignment failed')(error)
      if (request === run) state.value = { kind: 'modelFailed' }
    } finally {
      if (request === run) running = unfinished = false
    }
  }

  watch(target, (source) => {
    cancel()
    state.value = IDLE
    if (!source) return
    const next: Job = { source, recalibrate: false }
    job = next
    unfinished = true
    startTimer = setTimeout(() => void start(next), START_DELAY_MS)
  }, { immediate: true })

  watch(enabled, (on) => { if (!on) lyrics.applyWordTimes(lyrics.sourceLines, null) })

  /** 歌词自带逐字时间时，换成按歌声听出来的 */
  function recalibrate() {
    if (target.value) void start({ source: target.value, recalibrate: true })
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
    const change = offsetChange(offset, previous)
    if (!change || !source.length) return
    const latest = job
    if (change === 'source') {
      // 结果里记着换上时的偏移，另一个来源的不能接着用
      if (latest) void start(latest)
      return
    }
    if (state.value.kind === 'aligned') return
    // 正在算的那一次用的是旧偏移，从现在起不作数；连着调几下只在最后一次以后重来
    const again = unfinished ? latest : null
    cancel(true)
    job = again
    unfinished = again !== null
    const request = run
    void forgetLyricAlignment(source, identityOf(player.currentTrack), player.loadedPlaybackGeneration())
      .catch(warn('stored alignment not dropped'))
      .then(() => { if (request === run && again) void start(again) })
  })

  return { state, enabled, hasLyrics, recalibrate, restore }
})
