// 读一小部分 Markdown：标题、列表、引用、代码、粗体、斜体、删除线和链接。
// 没有闭合的记号当作普通文字，不会丢内容。图片和 HTML 不认，写了什么就显示什么
import type { PageParagraph, PageSpan } from './model'
import { isWebAddress } from './fields'

const MAX_PARAGRAPHS = 400
const MAX_NESTED = 6
const FENCE = '```'
const PAGE_LINK = 'page:'
const ESCAPED = '\\`*_~[]()#>-+.'

const HEADING = /^(#{1,4}) +(.+?)#*$/
const ITEM = /^( *)([-*+]|\d{1,4}[.)]) +(.+)$/
const QUOTE = /^> ?(.*)$/

export const plainSpan = (text: string): PageSpan => ({
  text, bold: false, italic: false, underline: false, strike: false, code: false, color: null, size: null, url: null, action: null,
})

type Look = Partial<PageSpan>

const MARKS: [mark: string, look: Look][] = [
  ['**', { bold: true }], ['__', { bold: true }], ['~~', { strike: true }], ['*', { italic: true }], ['_', { italic: true }],
]

/** `end` 是整个记号后面的位置，`literal` 的里面不再找别的记号 */
interface Mark { inside: string, end: number, literal: boolean, look: Look }

/** 连着写的几个记号从最外面开始用：`**粗 *斜***` 里最后两个是粗体的，单个的也不会去碰中间成对的 */
function endOf(text: string, from: number, mark: string): number {
  let at = text.indexOf(mark, from)
  while (at >= 0) {
    let after = at
    while (text[after] === mark[0]) after++
    if (at > from && (mark.length === 2 || after - at !== 2)) return after - mark.length
    at = text.indexOf(mark, after)
  }
  return -1
}

function closed(text: string, at: number, mark: string): string | null {
  const from = at + mark.length
  const end = mark === '`' ? text.indexOf(mark, from) : endOf(text, from, mark)
  return end <= from ? null : text.slice(from, end)
}

const isWord = (char: string | undefined): boolean => !!char && /[\p{L}\p{N}]/u.test(char)

/** `a * b * c` 和 `snake_case_name` 里的不算记号 */
function opens(text: string, at: number, mark: string, inside: string): boolean {
  if (/^\s|\s$/.test(inside)) return false
  return mark[0] !== '_' || !isWord(text[at - 1]) && !isWord(text[at + inside.length + mark.length * 2])
}

function styledAt(text: string, at: number): Mark | null {
  for (const [mark, look] of MARKS) {
    const inside = text.startsWith(mark, at) ? closed(text, at, mark) : null
    if (inside && opens(text, at, mark, inside)) return { inside, end: at + inside.length + mark.length * 2, literal: false, look }
  }
  return null
}

/** 网页只认 http 和 https，`page:编号` 打开这个模组自己的页面 */
function linkTo(target: string): Look | null {
  if (target.startsWith(PAGE_LINK)) {
    const page = target.slice(PAGE_LINK.length)
    return { action: { run: null, open: { page, params: {}, playlist: null, album: null, artist: null, section: null } } }
  }
  return isWebAddress(target) ? { url: target } : null
}

function linkAt(text: string, at: number): Mark | null {
  const middle = text.indexOf('](', at)
  const end = middle < 0 ? -1 : text.indexOf(')', middle)
  if (end < 0 || middle === at + 1) return null
  const look = linkTo(text.slice(middle + 2, end).trim())
  return look && { inside: text.slice(at + 1, middle), end: end + 1, literal: false, look }
}

function codeAt(text: string, at: number): Mark | null {
  const inside = closed(text, at, '`')
  return inside == null ? null : { inside, end: at + inside.length + 2, literal: true, look: { code: true } }
}

const READERS: Record<string, (text: string, at: number) => Mark | null> = {
  '`': codeAt, '[': linkAt, '*': styledAt, '_': styledAt, '~': styledAt,
}

const isEscaped = (text: string, at: number): boolean =>
  text[at] === '\\' && at + 1 < text.length && ESCAPED.includes(text[at + 1])

/** 从左到右找第一个成对的记号，里面的再读一遍。`look` 是外面已经套上的样子 */
function readSpans(text: string, depth: number, look: Look, into: PageSpan[]): PageSpan[] {
  let plain = ''
  const flush = () => {
    if (plain) into.push({ ...plainSpan(plain), ...look })
    plain = ''
  }
  for (let at = 0; at < text.length;) {
    if (isEscaped(text, at)) {
      plain += text[at + 1]
      at += 2
      continue
    }
    const found = depth > MAX_NESTED ? null : READERS[text[at]]?.(text, at) ?? null
    if (!found) {
      plain += text[at++]
      continue
    }
    flush()
    readInside(found, depth, look, into)
    at = found.end
  }
  flush()
  return into
}

function readInside(found: Mark, depth: number, look: Look, into: PageSpan[]): void {
  const inner = { ...look, ...found.look }
  if (found.literal) into.push({ ...plainSpan(found.inside), ...inner })
  else readSpans(found.inside, depth + 1, inner, into)
}

export const spansOf = (text: string): PageSpan[] => readSpans(text, 0, {}, [])

const paragraph = (kind: PageParagraph['kind'], spans: PageSpan[], level = 0, marker = ''): PageParagraph => ({ kind, spans, level, marker })

function lineOf(line: string): PageParagraph | null {
  const heading = HEADING.exec(line.trim())
  if (heading) return paragraph('heading', spansOf(heading[2].trim()), heading[1].length)
  const item = ITEM.exec(line)
  if (item) return paragraph('item', spansOf(item[3]), Math.min(item[1].length >> 1, 3), /^\d/.test(item[2]) ? item[2] : '•')
  const quote = QUOTE.exec(line.trim())
  return quote && paragraph('quote', spansOf(quote[1]))
}

/** 从围栏的下一行读到收尾的围栏，返回接着读的位置 */
function codeFrom(lines: readonly string[], from: number): { block: PageParagraph, next: number } {
  let end = from
  while (end < lines.length && lines[end].trim() !== FENCE) end++
  const text = lines.slice(from, end).join('\n')
  return { block: paragraph('code', [{ ...plainSpan(text), code: true }]), next: end + 1 }
}

const blockAt = (lines: readonly string[], at: number): { block: PageParagraph | null, next: number } =>
  (lines[at].trimStart().startsWith(FENCE) ? codeFrom(lines, at + 1) : { block: lineOf(lines[at]), next: at + 1 })

export function parseMarkdown(text: string): PageParagraph[] {
  const made: PageParagraph[] = []
  let body: string[] = []
  const endBody = () => {
    if (body.length) made.push(paragraph('body', spansOf(body.join('\n'))))
    body = []
  }
  const lines = text.split(/\r\n|\r|\n/)
  for (let at = 0; at < lines.length && made.length < MAX_PARAGRAPHS;) {
    const line = lines[at].trim()
    const { block, next } = blockAt(lines, at)
    at = next
    if (block || !line) endBody()
    else body.push(line)
    if (block) made.push(block)
  }
  endBody()
  return made
}
