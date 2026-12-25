// 读脚本交来的参数。少了、写错了都抛出说明，文字和手机端一样
import { ModFailure } from '../failure'
import type { ModInput } from '../host'
import { listOf, numberOf, textOf } from '../read'

export const UNKNOWN_SONG = 'unknown song: pass a song the app gave you, or one of your own source'
export const MAX_SONGS = 5_000
const MAX_AFTER = 1_073_741_823

export const missing = (name: string) => new ModFailure(`missing argument: ${name}`)

export function needText(input: ModInput, name: string): string {
  const text = textOf(input[name])
  if (text === null) throw missing(name)
  return text
}

export function needFlag(input: ModInput, name: string): boolean {
  const value = textOf(input[name])
  if (value !== 'true' && value !== 'false') throw missing(name)
  return value === 'true'
}

export function needNumber(input: ModInput, name: string): number {
  const value = numberOf(input[name])
  if (value === null) throw missing(name)
  return value
}

export function needList(input: ModInput, name: string): unknown[] {
  if (!Array.isArray(input[name])) throw missing(name)
  return listOf(input[name])
}

/** 去掉两头空格的名字，空的就抛出 `problem` */
export function needTitle(input: ModInput, limit: number, problem: string): string {
  const title = needText(input, 'title').trim().slice(0, limit)
  if (!title) throw new ModFailure(problem)
  return title
}

export function wholeOrNull(input: ModInput, name: string, low: number, high: number): number | null {
  if (input[name] == null) return null
  const value = numberOf(input[name])
  if (value === null || !Number.isInteger(value) || value < low || value > high) {
    throw new ModFailure(`${name} must be a whole number from ${low} to ${high}`)
  }
  return value
}

export function oneOf<T extends string>(value: string, allowed: readonly T[], what: string): T {
  const found = allowed.find(item => item === value)
  if (!found) throw new ModFailure(`unknown ${what}: ${value}, use one of ${allowed.join(', ')}`)
  return found
}

/** 编号会拼进请求里，只收平台真会给出的那些字符 */
export function needPlatformId(input: ModInput): string {
  const id = needText(input, 'id')
  if (!/^[A-Za-z0-9_:-]{1,100}$/.test(id)) throw new ModFailure('that id did not come from the app')
  return id
}

export interface ModPageRequest { after: number, limit: number }

export const MAX_PAGE = 500

export const pageOf = (input: ModInput): ModPageRequest => ({
  after: wholeOrNull(input, 'after', 0, MAX_AFTER) ?? 0,
  limit: wholeOrNull(input, 'limit', 1, MAX_PAGE) ?? 100,
})

/** 一次给一页，`next` 是下一页从第几条开始，没有了是 null */
export function pageAnswer<T, R>(all: readonly T[], page: ModPageRequest, describe: (item: T) => R): { items: R[], next: number | null } {
  const end = page.after + page.limit
  return { items: all.slice(page.after, end).map(describe), next: all.length > end ? end : null }
}
