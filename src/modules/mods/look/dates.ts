import type { ModDateRange } from '../types'

const two = (value: number): string => String(value).padStart(2, '0')

/** 本地日期，写成 yyyy-MM-dd */
export const localDay = (now: Date): string => `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`

export function isInRange(range: ModDateRange, today: string): boolean {
  const { from } = range
  const to = range.to ?? from
  const day = today.slice(-from.length)
  // 补零的日期按文字比较就是按先后比较
  return from <= to ? day >= from && day <= to : day >= from || day <= to
}

export const isActiveOn = (dates: readonly ModDateRange[], today: string): boolean =>
  dates.some(range => isInRange(range, today))

/** 离下一个零点还有多久。多等一秒，免得定时器早到一点还是同一天 */
export function msToNextDay(now: Date): number {
  const next = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1)
  return next.getTime() - now.getTime() + 1000
}
