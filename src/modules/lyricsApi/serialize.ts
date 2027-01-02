// 把当前歌词写成其他桌面歌词软件能读的文本：逐行是普通 LRC，逐字和后面有停顿的行是 <时间> 扩展 LRC，
// 译文另起一行、沿用同一个行首时间。音译不写：同一时间的第二行会被当成译文
import type { LyricLine, LyricWord } from '@/types/track'

type Line = Pick<LyricLine, 'startMs' | 'text' | 'translation'> & Partial<Pick<LyricLine, 'words' | 'durationMs'>>

const EMBEDDED_TIMESTAMP = /[[<]\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?[\]>]/g

function timestamp(ms: number): string {
  const total = Number.isFinite(ms) ? Math.max(0, Math.round(ms)) : 0
  const minutes = String(Math.floor(total / 60_000)).padStart(2, '0')
  const seconds = String(Math.floor(total % 60_000 / 1000)).padStart(2, '0')
  return `${minutes}:${seconds}.${String(total % 1000).padStart(3, '0')}`
}

/** 正文里的换行、时间标记和尖括号会被读成格式，不是歌词 */
function plainText(text: string): string {
  return text.replace(/\s*[\r\n]+\s*/g, ' ').replace(EMBEDDED_TIMESTAMP, '')
    .replaceAll('<', '＜').replaceAll('>', '＞')
}

const endOf = (word: LyricWord) => word.startMs + Math.max(0, word.durationMs)

/** 两个字之间有停顿时写出前一个字的结束，否则对方会一直唱到下一个字。
 *  重叠时不写：标记只能依次往后，与 SPW Lyrics 的写法相同 */
function pauseBefore(word: LyricWord, previous: LyricWord | undefined): string {
  if (!previous) return ''
  const end = endOf(previous)
  return end > previous.startMs && end < word.startMs ? `<${timestamp(end)}>` : ''
}

/** 这一句唱完到下一句之间有停顿时，它在哪里结束；首尾相接时为空。最后一句总是写，否则对方会一直唱到曲终。
 *  双语 LRC 的两行同时开始，时长可能只记在其中一行上 */
function endBeforePause(lines: readonly Line[], index: number): number | null {
  const { startMs } = lines[index]
  let end = startMs
  let next = index
  while (lines[next]?.startMs === startMs) end = Math.max(end, startMs + (lines[next++].durationMs || 0))
  return end > startMs && !(lines[next]?.startMs <= end) ? end : null
}

/** 普通 LRC 写不了结束时间，有停顿时把整句写成一个字 */
function plainBody(text: string, startMs: number, endMs: number | null): string {
  if (!text || endMs === null || endMs <= startMs) return text
  return `<${timestamp(startMs)}>${text}[${timestamp(endMs)}]`
}

function lineBody(line: Line, startMs: number, endMs: number | null): string {
  const words = (line.words ?? []).filter(word => word.text)
  if (!words.length) return plainBody(plainText(line.text).trim(), startMs, endMs)
  const timed = words.map((word, index) =>
    `${pauseBefore(word, words[index - 1])}<${timestamp(word.startMs)}>${plainText(word.text)}`).join('')
  return `${timed}[${timestamp(endOf(words[words.length - 1]))}]`
}

function hasText(line: Line): boolean {
  return [line.text, ...(line.words ?? []).map(word => word.text)].some(text => text.trim())
}

/** 双语 LRC 把译文写成同一时间的下一行，没有逐字时间，也没有另附译文 */
function isPlain(line: Line): boolean {
  return !line.words?.length && !line.translation
}

export function serializeLyrics(lines: readonly Line[]): string {
  const rows: string[] = []
  let previousStart = -1
  let previousLineStart = Number.NaN
  const shown = lines.filter(hasText)
  for (const [index, line] of shown.entries()) {
    const lineStart = Math.round(line.startMs) || 0
    // 译文保留相同时间对方才认得出；逐字的对唱错开 1 ms，免得也被当成译文
    const shared = isPlain(line) && lineStart === previousLineStart
    const startMs = shared ? previousStart : Math.max(previousStart + 1, lineStart)
    previousStart = startMs
    previousLineStart = lineStart
    const start = `[${timestamp(startMs)}]`
    // 译文行带上时间标记就不再被当成译文
    rows.push(`${start}${lineBody(line, startMs, shared ? null : endBeforePause(shown, index))}`)
    const translation = plainText(line.translation ?? '').trim()
    if (translation) rows.push(`${start}${translation}`)
  }
  return rows.join('\n')
}
