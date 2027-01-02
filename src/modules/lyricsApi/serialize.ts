// 把当前歌词写成其他桌面歌词软件能读的文本：逐行是普通 LRC，逐字是 <时间> 扩展 LRC，
// 译文另起一行、沿用同一个行首时间。音译不写：同一时间的第二行会被当成译文
import type { LyricLine } from '@/types/track'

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

function lineBody(line: Line): string {
  const words = (line.words ?? []).filter(word => word.text)
  if (!words.length) return plainText(line.text).trim()
  const last = words[words.length - 1]
  const timed = words.map(word => `<${timestamp(word.startMs)}>${plainText(word.text)}`).join('')
  return `${timed}[${timestamp(last.startMs + Math.max(0, last.durationMs))}]`
}

export function serializeLyrics(lines: readonly Line[]): string {
  const rows: string[] = []
  let previousStart = -1
  let previousLineStart = Number.NaN
  for (const line of lines) {
    if (!line.text.trim() && !line.words?.some(word => word.text.trim())) continue
    const lineStart = Math.round(line.startMs) || 0
    // 双语 LRC 把译文写成同一时间的下一行，保留相同时间对方才认得出；逐字的对唱错开 1 ms，免得也被当成译文
    const isPlain = !line.words?.length && !line.translation
    const startMs = isPlain && lineStart === previousLineStart ? previousStart : Math.max(previousStart + 1, lineStart)
    previousStart = startMs
    previousLineStart = lineStart
    const start = `[${timestamp(startMs)}]`
    rows.push(`${start}${lineBody(line)}`)
    const translation = plainText(line.translation ?? '').trim()
    if (translation) rows.push(`${start}${translation}`)
  }
  return rows.join('\n')
}
