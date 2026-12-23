// 歌词逐字对齐的后端命令和状态（对齐 Android LyricAlignUpdate / WordAlignmentStatus）
import { Channel, invoke } from '@tauri-apps/api/core'
import type { LyricLine } from '@/types/track'

export type AlignOutcome =
  | { status: 'aligned', lines: LyricLine[], trustedLines: number, totalLines: number }
  | { status: 'nativeTimes' | 'noMatch' | 'unsupportedLyrics' | 'audioFailed' | 'notInstalled' | 'modelFailed' | 'stopped' }

/** `waitingForCache` 是电脑在省流，不要给低音质地址 */
export type AlignProgress = { stage: 'waitingForAudio' | 'waitingForCache' } | { stage: 'listening', progress: number }

/** 这首歌对到哪一步；`idle` 是还没开始 */
export type WordAlignmentState =
  | { kind: 'idle' | 'waiting' | 'metered' | 'nativeTimes' | 'noMatch' | 'unsupportedLyrics' | 'audioFailed' | 'modelFailed' }
  | { kind: 'listening', progress: number }
  | { kind: 'aligned', trustedLines: number, totalLines: number, recalibrated: boolean }

export interface AlignRequest {
  lines: LyricLine[]
  /** 这首歌的播放代际，后端据此认出中途换歌 */
  generation: number
  /** 有效歌词偏移，大于零表示歌词提前 */
  lyricOffsetMs: number
  recalibrate: boolean
}

/** 后端的时间是整数毫秒；字幕换算来的可能带小数 */
function wholeMs(value: number): number {
  return Number.isFinite(value) ? Math.round(value) : 0
}

function backendLines(lines: readonly LyricLine[]): LyricLine[] {
  return lines.map(line => ({
    ...line,
    startMs: wholeMs(line.startMs),
    durationMs: wholeMs(line.durationMs),
    words: line.words.map(word => ({ ...word, startMs: wholeMs(word.startMs), durationMs: wholeMs(word.durationMs) })),
  }))
}

export function alignLyrics(request: AlignRequest, onProgress: (progress: AlignProgress) => void) {
  return invoke<AlignOutcome>('align_lyrics', {
    request: { ...request, lines: backendLines(request.lines), lyricOffsetMs: wholeMs(request.lyricOffsetMs) },
    onProgress: new Channel<AlignProgress>(onProgress),
  })
}

/** 歌还没缓存完时，另给同一份录音的低音质地址，按顺序试 */
export function offerAlignmentAudio(generation: number, urls: string[]) {
  return invoke<void>('offer_alignment_audio', { generation, urls })
}

export function stopLyricAlignment() {
  return invoke<void>('stop_lyric_alignment')
}

/** 把重新校准过的歌词换回自带的逐字时间 */
export function restoreLyricTimes(lines: LyricLine[]) {
  return invoke<void>('restore_lyric_times', { lines: backendLines(lines) })
}

/** 显示原来的歌词时调过偏移，丢掉按旧偏移存下的结果 */
export function forgetLyricAlignment(lines: LyricLine[], generation: number) {
  return invoke<void>('forget_lyric_alignment', { lines: backendLines(lines), generation })
}

export interface StatusText {
  key: string
  params?: Record<string, string | number>
}

/** 不带数字的状态各对应一句话 */
const PLAIN_TEXT_KEYS: Record<Exclude<WordAlignmentState['kind'], 'listening' | 'aligned'>, string> = {
  idle: 'word_alignment.ready',
  waiting: 'word_alignment.waiting',
  metered: 'word_alignment.metered',
  nativeTimes: 'word_alignment.native',
  noMatch: 'word_alignment.no_match',
  unsupportedLyrics: 'word_alignment.language',
  audioFailed: 'word_alignment.failed',
  modelFailed: 'word_alignment.model_failed',
}

/** 开关下面的一行说明；`hasLyrics` 为假时先说明没有歌词 */
export function wordAlignmentText(state: WordAlignmentState, hasLyrics: boolean): StatusText {
  if (!hasLyrics) return { key: 'word_alignment.no_lyrics' }
  if (state.kind === 'listening') {
    return { key: 'word_alignment.listening', params: { percent: Math.round(state.progress * 100) } }
  }
  if (state.kind === 'aligned') {
    return {
      key: state.recalibrated ? 'word_alignment.recalibrated' : 'word_alignment.done',
      params: { trusted: state.trustedLines, total: state.totalLines },
    }
  }
  return { key: PLAIN_TEXT_KEYS[state.kind] }
}
