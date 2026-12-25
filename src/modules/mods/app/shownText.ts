// 模组写给系统媒体控件的两行字
import { isFields, textOf } from '../read'

const MAX_CHARS = 200

export interface ShownText {
  title: string | null
  subtitle: string | null
}

/** 控件上只有一行的位置，换行都收成空格 */
function oneLine(value: unknown): string | null {
  const text = (textOf(value) ?? '').split(/\r?\n/).map(line => line.trim()).filter(Boolean).join(' ')
  return text.slice(0, MAX_CHARS) || null
}

/** 直接回答文字就是只改第一行。两行都不改时是 null */
export function shownTextOf(answer: unknown): ShownText | null {
  const { title, subtitle } = isFields(answer) ? answer : { title: answer, subtitle: null }
  const shown = { title: oneLine(title), subtitle: oneLine(subtitle) }
  return shown.title || shown.subtitle ? shown : null
}
