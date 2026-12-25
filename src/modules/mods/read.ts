// 读脚本写的内容。每一项都可能缺、类型不对或者长得离谱
export type Fields = Record<string, unknown>

export const isFields = (value: unknown): value is Fields =>
  !!value && typeof value === 'object' && !Array.isArray(value)

export const fieldsOf = (value: unknown): Fields => (isFields(value) ? value : {})
export const listOf = (value: unknown): unknown[] => (Array.isArray(value) ? value : [])

/** 数字和真假也当文字读，和 Android 的 contentOrNull 一样 */
export function textOf(value: unknown): string | null {
  if (typeof value === 'string') return value
  return typeof value === 'number' || typeof value === 'boolean' ? String(value) : null
}

export const clippedText = (value: unknown, limit: number): string => (textOf(value) ?? '').slice(0, limit)

export function numberOf(value: unknown): number | null {
  const number = typeof value === 'string' && value.trim() ? Number(value) : value
  return typeof number === 'number' && Number.isFinite(number) ? number : null
}

export const clamp = (value: number, low: number, high: number): number => Math.min(high, Math.max(low, value))
