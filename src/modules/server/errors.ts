// 后端把服务器失败写成 `subsonic:<类别>`，不含地址和账号；界面按类别给出本地化提示
export const SERVER_ERROR_CODES = [
  'auth', 'auth_method', 'protocol', 'forbidden', 'missing', 'rate_limit', 'service', 'network',
  'timeout', 'tls', 'response', 'unavailable', 'config_changed', 'input', 'storage',
] as const
export type ServerErrorCode = typeof SERVER_ERROR_CODES[number]

/** 稍后再试可能成功的失败；账号、权限、资源不存在这类重试没有意义 */
const TRANSIENT_CODES: ReadonlySet<ServerErrorCode> = new Set(['rate_limit', 'service', 'network', 'timeout'])

export function serverErrorCode(error: unknown): ServerErrorCode | null {
  const message = error instanceof Error ? error.message : String(error ?? '')
  const code = /\bsubsonic:([a-z_]+)/.exec(message)?.[1]
  return SERVER_ERROR_CODES.find(known => known === code) ?? null
}

export function isTransientServerError(code: ServerErrorCode | null): boolean {
  return !!code && TRANSIENT_CODES.has(code)
}

/** 服务器限流时要求等待的时长（Retry-After），后端附在类别后面；没有要求时为 0 */
export function serverRetryAfterMs(message: string): number {
  return Number(/\bsubsonic:[a-z_]+ retry_after_ms=(\d+)/.exec(message)?.[1] ?? 0)
}

export function serverErrorMessageKey(error: unknown): string {
  return `server.error_${serverErrorCode(error) ?? 'unknown'}`
}
