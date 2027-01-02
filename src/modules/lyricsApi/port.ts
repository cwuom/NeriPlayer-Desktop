/** 与后端 neri-lyrics-api 的 DEFAULT_PORT、MIN_PORT 一致 */
export const DEFAULT_LYRICS_API_PORT = 47832
export const MIN_LYRICS_API_PORT = 1024
export const MAX_LYRICS_API_PORT = 65535

export function isLyricsApiPort(value: number): boolean {
  return Number.isInteger(value) && value >= MIN_LYRICS_API_PORT && value <= MAX_LYRICS_API_PORT
}

/** 夹到边界会得到用户没填过的端口，超出范围时直接用默认值 */
export function normalizeLyricsApiPort(value: number): number {
  return isLyricsApiPort(value) ? value : DEFAULT_LYRICS_API_PORT
}
