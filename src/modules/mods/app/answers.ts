// 读钩子的回答。模组只能在给它看的内容里挑、排、改字，编不出新的来
import { fieldsOf, isFields, listOf, textOf, type Fields } from '../read'

const MAX_TEXT = 512
export const MAX_QUERY = 200
export const MAX_SHARE = 4_000

/** 回答 `false` 或者 `{ allow: false }` 就是不同意 */
export const isRefusal = (answer: unknown): boolean =>
  answer === false || (isFields(answer) && answer.allow === false)

/** 直接回答一段文字，或者写在 `name` 里。空的、和原来一样的是 null */
export function wordsOf(answer: unknown, name: string, limit: number): string | null {
  const text = (typeof answer === 'string' ? answer : textOf(fieldsOf(answer)[name]))?.trim().slice(0, limit)
  return text || null
}

export const listIn = (answer: unknown, name: string): unknown[] | null => {
  const list = Array.isArray(answer) ? answer : fieldsOf(answer)[name]
  return Array.isArray(list) ? listOf(list) : null
}

/** 改过的文字，没写、空的或者和给它看的一样时是 null */
export function editedText(value: unknown, shown: string): string | null {
  const text = textOf(value)?.trim().slice(0, MAX_TEXT)
  return text && text !== shown.trim() ? text : null
}

export interface Listed { id: string, source?: string, partId?: string }

const partOf = (value: Fields | Listed): string => {
  const { id, partId } = value as Fields
  return `${textOf(id)}|${textOf(partId) ?? ''}`
}
const wholeOf = (value: Fields | Listed): string => `${textOf((value as Fields).source) ?? ''}|${partOf(value)}`

class Shelf<T> {
  private readonly places = new Map<string, number[]>()
  private readonly sources = new Map<string, Set<string>>()

  constructor(private readonly items: readonly T[], shown: readonly Listed[]) {
    shown.forEach((item, index) => {
      for (const key of new Set([wholeOf(item), `*|${partOf(item)}`])) this.places.set(key, [...this.places.get(key) ?? [], index])
      const sources = this.sources.get(partOf(item)) ?? new Set()
      this.sources.set(partOf(item), sources.add(item.source ?? ''))
    })
  }

  /** 没写来源、又有几个来源的编号一样时，分不清是哪一个，不要 */
  private keyFor(value: Fields): string | null {
    if (value.source != null) return wholeOf(value)
    return this.sources.get(partOf(value))?.size === 1 ? `*|${partOf(value)}` : null
  }

  take(value: Fields, used: Set<number>): { item: T, index: number } | null {
    const key = this.keyFor(value)
    const index = key === null ? undefined : this.places.get(key)?.find(place => !used.has(place))
    if (index === undefined) return null
    used.add(index)
    return { item: this.items[index], index }
  }
}

/**
 * 照回答重新排一遍。只认给过它的那些，每一个只用一次，`edit` 把改过的字并进去。
 * 没有变化或者回答的不是一个列表时，返回原来的那个数组
 */
export function rearranged<T>(
  items: readonly T[], shown: readonly Listed[], answer: unknown, edit: (item: T, value: Fields) => T = item => item,
): readonly T[] {
  const list = listIn(answer, 'items')
  if (!list) return items
  const shelf = new Shelf(items, shown)
  const used = new Set<number>()
  const result: T[] = []
  for (const value of list) {
    // 只写一个编号也行
    const fields = isFields(value) ? value : { id: value }
    const found = shelf.take(fields, used)
    if (found) result.push(edit(found.item, fields))
  }
  const same = result.length === items.length && result.every((item, index) => item === items[index])
  return same ? items : result
}
