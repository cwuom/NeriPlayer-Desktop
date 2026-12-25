import type { ModLogLine } from '../types'

const two = (value: number): string => String(value).padStart(2, '0')

/** 日志里的一行：几点几分、轻重、内容 */
export function logLine({ at, level, message }: ModLogLine): string {
  const time = new Date(at)
  return `${two(time.getHours())}:${two(time.getMinutes())}:${two(time.getSeconds())} ${level.toUpperCase()} ${message}`
}
