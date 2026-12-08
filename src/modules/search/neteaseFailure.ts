/** 与 Rust 端 NeteaseApiFailure 的错误串对应（neri-platform api/netease/errors.rs），格式两边要一起改 */
const FAILURE_PATTERN = /\bNETEASE_(RISK_CONTROL|THROTTLED|API) code=(-?\d+)/

export type NeteaseFailureKind = 'risk_control' | 'throttled' | 'api'

export interface NeteaseFailure {
  kind: NeteaseFailureKind
  code: number
}

const FAILURE_TEXT_KEYS: Record<NeteaseFailureKind, string> = {
  risk_control: 'explore.netease_risk_control',
  throttled: 'explore.netease_throttled',
  api: 'explore.netease_api_code',
}

export function parseNeteaseFailure(error: unknown): NeteaseFailure | null {
  const message = error instanceof Error ? error.message : String(error ?? '')
  const match = FAILURE_PATTERN.exec(message)
  return match ? { kind: match[1].toLowerCase() as NeteaseFailureKind, code: Number(match[2]) } : null
}

/** 风控、限流短时间内再请求只会延长限制，不能自动重试 */
export function isNeteaseRetryBlocked(error: unknown): boolean {
  const kind = parseNeteaseFailure(error)?.kind
  return kind === 'risk_control' || kind === 'throttled'
}

/** 给出可操作的失败原因（换网络 / 稍后再试 / 错误码）；不是网易云业务码失败时返回 null，由调用方用通用文案 */
export function neteaseFailureText(error: unknown): { key: string; params: { code: number } } | null {
  const failure = parseNeteaseFailure(error)
  return failure ? { key: FAILURE_TEXT_KEYS[failure.kind], params: { code: failure.code } } : null
}

// 网易云要求登录才给结果的业务码（对齐 Android buildHomeErrorText）
const LOGIN_REQUIRED_CODE = 50_000_005
// Rust AppError::Network 的显示前缀（neri-common error.rs）
const NETWORK_ERROR_PREFIX = 'Network error:'

/** 首页分区失败文案（对齐 Android buildHomeErrorText）：要登录、网络问题和业务码各给具体原因，其余用通用文案 */
export function homeSectionFailureText(error: unknown): { key: string; params?: { code: number } } {
  if (parseNeteaseFailure(error)?.code === LOGIN_REQUIRED_CODE) return { key: 'home.recommend_login_required' }
  const failure = neteaseFailureText(error)
  if (failure) return failure
  const message = error instanceof Error ? error.message : String(error ?? '')
  return { key: message.startsWith(NETWORK_ERROR_PREFIX) ? 'home.recommend_network_error' : 'home.recommend_load_failed' }
}
