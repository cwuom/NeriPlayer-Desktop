// 把当前歌词写成其他桌面歌词软件能读的文本：逐行是普通 LRC，逐字是 <时间> 扩展 LRC，
// 译文另起一行、沿用同一个行首时间。音译不写：同一时间的第二行会被当成译文
import type { LyricLine, LyricWord } from '@/types/track'

type Line = Pick<LyricLine, 'startMs' | 'text' | 'translation'> & { words?: LyricLine['words'] }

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

function lineBody(line: Line): string {
  const words = (line.words ?? []).filter(word => word.text)
  if (!words.length) return plainText(line.text).trim()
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
  for (const line of lines.filter(hasText)) {
    const lineStart = Math.round(line.startMs) || 0
    // 译文保留相同时间对方才认得出；逐字的对唱错开 1 ms，免得也被当成译文
    const shared = isPlain(line) && lineStart === previousLineStart
    const startMs = shared ? previousStart : Math.max(previousStart + 1, lineStart)
    previousStart = startMs
    previousLineStart = lineStart
    const start = `[${timestamp(startMs)}]`
    rows.push(`${start}${lineBody(line)}`)
    const translation = plainText(line.translation ?? '').trim()
    if (translation) rows.push(`${start}${translation}`)
  }
  return rows.join('\n')
}
