import { describe, expect, it } from 'vitest'
import { playbackFailureText } from '../failureText'
import { playbackFailureMessageKey } from '../../playbackFailure'

const poTokenError = (code: string) => `API error: YouTube GVS PO token unavailable: ${code}`

describe('playbackFailureText', () => {
  const text = (reason: Parameters<typeof playbackFailureText>[0], message = '') =>
    playbackFailureText(reason, message, (key, params) => (params ? `${key} ${JSON.stringify(params)}` : key))

  it('keeps the message of errors without a known reason', () => {
    expect(text(null, 'decode')).toBe('player.play_failed {"msg":"decode"}')
    expect(text('stream_error', 'decode')).toBe('player.play_failed {"msg":"decode"}')
  })

  it('reads the kind of a server failure out of the message', () => {
    expect(text(null, 'subsonic:auth')).toBe(playbackFailureMessageKey('server_error', 'subsonic:auth'))
    expect(text('server_error', 'subsonic:timeout')).toBe(playbackFailureMessageKey('server_error', 'subsonic:timeout'))
  })

  it('shows what a mod said, or the words of the app', () => {
    expect(text('mod_refused', '需要会员')).toBe('需要会员')
    expect(text('mod_failed', 'x')).toBe('mods.song_failed ["x"]')
  })

  it('explains the other reasons', () => {
    expect(text('requires_login', 'x')).toBe('player.playback_login_required')
    expect(text('url_error', 'x')).toBe('player.playback_url_error {"msg":"x"}')
    expect(text('po_token_unavailable', poTokenError('empty'))).toBe('player.playback_youtube_po_token_unavailable_empty {"code":"empty"}')
    expect(text('po_token_unavailable', 'x')).toBe('player.playback_youtube_po_token_unavailable_timeout {"code":"timeout"}')
  })
})
