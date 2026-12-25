// 交给模组的歌词：整首的是 LRC 文字，正在唱的那一行带着每个词的时间
import type { LyricLine } from '@/types/track'

function stamp(ms: number): string {
  const time = Math.max(0, Math.round(ms))
  const part = (value: number, length: number) => String(value).padStart(length, '0')
  return `[${part(Math.floor(time / 60_000), 2)}:${part(Math.floor(time / 1_000) % 60, 2)}.${part(time % 1_000, 3)}]`
}

function lrcOf(lines: readonly LyricLine[], read: (line: LyricLine) => string | null | undefined): string | null {
  const texts = lines.flatMap(line => (read(line)?.trim() ? [`${stamp(line.startMs)}${read(line)}`] : []))
  return texts.length ? texts.join('\n') : null
}

export const lyricTexts = (lines: readonly LyricLine[]) => ({
  lyric: lrcOf(lines, line => line.text),
  translated: lrcOf(lines, line => line.translation),
  romanized: lrcOf(lines, line => line.roman),
})

/** `position` 时在唱第几行，还没开始是 -1 */
export function lineAt(lines: readonly LyricLine[], positionMs: number): number {
  let [low, high] = [0, lines.length]
  while (low < high) {
    const middle = (low + high) >> 1
    if (lines[middle].startMs <= positionMs) low = middle + 1
    else high = middle
  }
  return low - 1
}

/** 还有多久唱到下一行，歌词里的时间。已经是最后一行时是 null */
export const untilNextLine = (lines: readonly LyricLine[], index: number, positionMs: number): number | null =>
  (lines[index + 1] ? Math.max(0, lines[index + 1].startMs - positionMs) : null)

/** 歌词里的时间减去 `offsetMs` 就是歌曲里的时间。前奏和两句之间的空行当作没有在唱 */
export function lineReport(lines: readonly LyricLine[], index: number, offsetMs: number) {
  const line = lines[index]
  if (!line?.text.trim()) return { index: -1, text: '', translation: null, startMs: 0, endMs: 0, words: [] }
  const at = (ms: number) => Math.max(0, Math.round(ms - offsetMs))
  const endMs = line.durationMs > 0 ? line.startMs + line.durationMs : lines[index + 1]?.startMs ?? line.startMs
  return {
    index, text: line.text, translation: line.translation?.trim() ? line.translation : null, startMs: at(line.startMs), endMs: at(endMs),
    words: line.words.map(word => ({ text: word.text, startMs: at(word.startMs), endMs: at(word.startMs + word.durationMs) })),
  }
}
