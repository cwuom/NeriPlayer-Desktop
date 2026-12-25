/**
 * 模组换的界面文字
 *
 * 模组写的是手机端的文字名字和占位符（%1$s），这里换成电脑端的名字和写法（{count}）。手机上有、电脑上没有的
 * 文字直接忽略。换上去的一律当普通文字，不会被当成链接、复数或者别的占位符
 */
import type { ModTexts } from './appearance'
import { textsFor } from './appearance'

/** 手机端名字 -> `电脑端名字|占位符`。几处用同一段文字时名字用空格隔开 */
export type TextNames = Readonly<Record<string, string>>

const MAX_CHARS = 500
/** 模组管理、授权、登录这些界面的文字不允许替换，用户看到的风险说明必须是应用自己的 */
const PROTECTED = ['mod_', 'mcp_']
const PLACEHOLDER = /%(?:(\d+)\$)?([-#+ 0,(]*\d*(?:\.\d+)?[a-zA-Z%])/g
/** vue-i18n 里有特别含义的字符 */
const SPECIAL = /[{}@|$%]/g

const plain = (text: string): string => text.replace(SPECIAL, mark => `{'${mark}'}`)

/** 占位符必须和原文一致，不然数字会填错地方。没有编号的按出现的先后算 */
export function toDesktopText(text: string, names: readonly string[]): string | null {
  if (text.length > MAX_CHARS) return null
  if (!names.length) return plain(text)
  const used = new Set<number>()
  let next = 0
  let end = 0
  let written = ''
  for (const match of text.matchAll(PLACEHOLDER)) {
    written += plain(text.slice(end, match.index))
    end = match.index + match[0].length
    if (match[2] === '%') {
      written += plain('%')
      continue
    }
    const index = Number(match[1] ?? ++next)
    if (!names[index - 1]) return null
    used.add(index)
    written += `{${names[index - 1]}}`
  }
  return used.size === names.length ? written + plain(text.slice(end)) : null
}

/** 换上哪些文字，键是电脑端的名字 */
export function overridesFor(texts: ModTexts, language: string, table: TextNames): Record<string, string> {
  const overrides: Record<string, string> = {}
  for (const [name, text] of Object.entries(textsFor(texts, language))) {
    if (!Object.prototype.hasOwnProperty.call(table, name) || PROTECTED.some(prefix => name.startsWith(prefix))) continue
    const [keys, names] = table[name].split('|')
    const written = toDesktopText(text, names ? names.split(',') : [])
    if (written !== null) for (const key of keys.split(' ')) overrides[key] = written
  }
  return overrides
}
