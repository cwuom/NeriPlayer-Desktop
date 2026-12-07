import { describe, expect, it } from 'vitest'
import {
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
