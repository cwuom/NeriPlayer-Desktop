import { describe, expect, it } from 'vitest'
import {
  isForbiddenStreamError,
  keepForbiddenStreamError,
  playbackFailureMessageKey,
  poTokenUnavailableCode,
} from '@/modules/playback/playbackFailure'

const poTokenError = (code: string) => `API error: YouTube GVS PO token unavailable: ${code}`

describe('poTokenUnavailableCode', () => {
  it('reads the short code the backend appends', () => {
    expect(poTokenUnavailableCode(poTokenError('empty'))).toBe('empty')
    expect(poTokenUnavailableCode(poTokenError('timeout'))).toBe('timeout')
  })

  it('ignores unknown codes and unrelated errors', () => {
    expect(poTokenUnavailableCode(poTokenError('other'))).toBeNull()
    expect(poTokenUnavailableCode('API error: YouTube playback failed: WEB_REMIX:no_playable_audio')).toBeNull()
    expect(poTokenUnavailableCode('')).toBeNull()
  })
})

describe('playbackFailureMessageKey', () => {
  it('picks the PO token message by the short code', () => {
    expect(playbackFailureMessageKey('po_token_unavailable', poTokenError('empty')))
      .toBe('player.playback_youtube_po_token_unavailable_empty')
    expect(playbackFailureMessageKey('po_token_unavailable', poTokenError('timeout')))
      .toBe('player.playback_youtube_po_token_unavailable_timeout')
  })

  it('falls back to the timeout message when the PO token code is missing', () => {
    expect(playbackFailureMessageKey('po_token_unavailable'))
      .toBe('player.playback_youtube_po_token_unavailable_timeout')
    expect(playbackFailureMessageKey('po_token_unavailable', poTokenError('other')))
      .toBe('player.playback_youtube_po_token_unavailable_timeout')
  })

  it('maps other reasons to their fixed message regardless of the error text', () => {
    expect(playbackFailureMessageKey('no_permission')).toBe('player.playback_no_permission')
    expect(playbackFailureMessageKey('requires_login', poTokenError('empty'))).toBe('player.playback_login_required')
  })
})

describe('isForbiddenStreamError', () => {
  it('accepts only an explicit HTTP 403 or a forbidden status', () => {
    expect(isForbiddenStreamError('remote range request forbidden: 403 Forbidden')).toBe(true)
    expect(isForbiddenStreamError(new Error('HTTP 403 Forbidden: stream fetch failed'))).toBe(true)
    expect(isForbiddenStreamError('HLS: request returned HTTP 403')).toBe(true)
  })

  it('ignores byte counts and other statuses that merely contain 403', () => {
    expect(isForbiddenStreamError('stream truncated: downloaded 403 bytes, expected 4096')).toBe(false)
    expect(isForbiddenStreamError('stream truncated: downloaded 1024 bytes, expected 403')).toBe(false)
    expect(isForbiddenStreamError('remote range request unauthorized: 401 Unauthorized')).toBe(false)
    expect(isForbiddenStreamError(undefined)).toBe(false)
  })
})

describe('keepForbiddenStreamError', () => {
  const forbidden = new Error('remote range request forbidden: 403 Forbidden')
  const timeout = new Error('Timed out waiting for decoded audio')

  it('keeps the streaming 403 when the fallback failed for another reason', () => {
    expect(keepForbiddenStreamError(forbidden, timeout)).toBe(forbidden)
  })

  it('reports the fallback error otherwise', () => {
    const fallbackForbidden = new Error('HTTP 403 Forbidden: stream fetch failed')
    expect(keepForbiddenStreamError(forbidden, fallbackForbidden)).toBe(fallbackForbidden)
    expect(keepForbiddenStreamError(new Error('Remote source does not support seekable HTTP Range'), timeout)).toBe(timeout)
  })
})
