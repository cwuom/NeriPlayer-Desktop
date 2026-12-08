import { describe, expect, it } from 'vitest'
import { homeSectionFailureText, isNeteaseRetryBlocked, neteaseFailureText, parseNeteaseFailure } from '@/modules/search/neteaseFailure'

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

describe('homeSectionFailureText', () => {
  it('asks guests to sign in when NetEase requires a login (Android buildHomeErrorText)', () => {
    expect(homeSectionFailureText('API error: NETEASE_API code=50000005')).toEqual({ key: 'home.recommend_login_required' })
  })

  it('tells network failures apart without showing the raw request details', () => {
    expect(homeSectionFailureText('Network error: error sending request for url (https://music.163.com/weapi/x)')).toEqual({ key: 'home.recommend_network_error' })
    expect(homeSectionFailureText(new Error('Network error: operation timed out'))).toEqual({ key: 'home.recommend_network_error' })
  })

  it('keeps the business code reasons and falls back to the generic text', () => {
    expect(homeSectionFailureText('API error: NETEASE_RISK_CONTROL code=-462')).toEqual({ key: 'explore.netease_risk_control', params: { code: -462 } })
    expect(homeSectionFailureText('API error: NETEASE_API code=500')).toEqual({ key: 'explore.netease_api_code', params: { code: 500 } })
    expect(homeSectionFailureText('JSON error: expected value')).toEqual({ key: 'home.recommend_load_failed' })
    expect(homeSectionFailureText(null)).toEqual({ key: 'home.recommend_load_failed' })
  })
})
