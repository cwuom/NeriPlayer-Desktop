// 歌词逐字对齐的后端命令和状态（对齐 Android LyricAlignUpdate / WordAlignmentStatus）
import { Channel, invoke } from '@tauri-apps/api/core'
import type { LyricLine } from '@/types/track'

export type AlignOutcome =
  | { status: 'aligned', lines: LyricLine[], trustedLines: number, totalLines: number }
  | { status: 'nativeTimes' | 'noMatch' | 'unsupportedLyrics' | 'audioFailed' | 'notInstalled' | 'modelFailed' | 'stopped' }

export type AlignProgress = { stage: 'waitingForAudio' } | { stage: 'listening', progress: number }

/** 这首歌对到哪一步；`idle` 是还没开始 */
export type WordAlignmentState =
  | { kind: 'idle' | 'waiting' | 'nativeTimes' | 'noMatch' | 'unsupportedLyrics' | 'audioFailed' | 'modelFailed' }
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

/** 开关下面的一行说明；`hasLyrics` 为假时先说明没有歌词 */
export function wordAlignmentText(state: WordAlignmentState, hasLyrics: boolean): StatusText {
  if (!hasLyrics) return { key: 'word_alignment.no_lyrics' }
  switch (state.kind) {
    case 'waiting': return { key: 'word_alignment.waiting' }
    case 'listening': return { key: 'word_alignment.listening', params: { percent: Math.round(state.progress * 100) } }
    case 'aligned': return {
      key: state.recalibrated ? 'word_alignment.recalibrated' : 'word_alignment.done',
      params: { trusted: state.trustedLines, total: state.totalLines },
    }
    case 'nativeTimes': return { key: 'word_alignment.native' }
    case 'noMatch': return { key: 'word_alignment.no_match' }
    case 'unsupportedLyrics': return { key: 'word_alignment.language' }
    case 'audioFailed': return { key: 'word_alignment.failed' }
    case 'modelFailed': return { key: 'word_alignment.model_failed' }
    default: return { key: 'word_alignment.ready' }
  }
}
