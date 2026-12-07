import { describe, expect, it } from 'vitest'
import { isNeteaseRetryBlocked, neteaseFailureText, parseNeteaseFailure } from '@/modules/search/neteaseFailure'

describe('parseNeteaseFailure', () => {
  it('reads the classification and code from serialized Rust errors', () => {
    expect(parseNeteaseFailure('API error: NETEASE_RISK_CONTROL code=-462: 验证成功后，可进行下一步操作哦~')).toEqual({ kind: 'risk_control', code: -462 })
    expect(parseNeteaseFailure(new Error('API error: NETEASE_THROTTLED code=405'))).toEqual({ kind: 'throttled', code: 405 })
    expect(parseNeteaseFailure('API error: NETEASE_API code=50000005')).toEqual({ kind: 'api', code: 50000005 })
  })

  it('ignores errors that do not come from a NetEase business code', () => {
    for (const error of ['Network error: error sending request', 'api_code=-460', 'XNETEASE_API code=1', null, undefined, { code: -462 }]) {
      expect(parseNeteaseFailure(error)).toBeNull()
    }
  })
})

describe('isNeteaseRetryBlocked', () => {
  it('blocks automatic retries only for risk control and throttling', () => {
    expect(isNeteaseRetryBlocked('API error: NETEASE_RISK_CONTROL code=-444')).toBe(true)
    expect(isNeteaseRetryBlocked('API error: NETEASE_THROTTLED code=416')).toBe(true)
    expect(isNeteaseRetryBlocked('API error: NETEASE_API code=500')).toBe(false)
    expect(isNeteaseRetryBlocked('Network error: timeout')).toBe(false)
  })
})

describe('neteaseFailureText', () => {
  it('maps each classification to its localized reason with the code', () => {
    expect(neteaseFailureText('API error: NETEASE_RISK_CONTROL code=-462')).toEqual({ key: 'explore.netease_risk_control', params: { code: -462 } })
    expect(neteaseFailureText('API error: NETEASE_THROTTLED code=405')).toEqual({ key: 'explore.netease_throttled', params: { code: 405 } })
    expect(neteaseFailureText('API error: NETEASE_API code=500')).toEqual({ key: 'explore.netease_api_code', params: { code: 500 } })
    expect(neteaseFailureText('timeout')).toBeNull()
  })
})
