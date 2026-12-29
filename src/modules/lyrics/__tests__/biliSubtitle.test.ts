import { describe, expect, it } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { biliSubtitleHints } from '@/modules/lyrics/biliSubtitle'

const track = (syncPayload?: Record<string, unknown>): TrackInfo => ({
  id: 'bilibili:BV1xx411c7mD', title: 'Displayed title', artist: 'UP', album: 'Bilibili',
  durationMs: 180_000, coverUrl: '', audioUrl: '', source: 'bilibili', syncPayload,
})

describe('biliSubtitleHints', () => {
  it('prefers the trimmed Android song name and marks tracks with an audio id as current', () => {
    expect(biliSubtitleHints(track({ name: '  Original song  ', audioId: '123456' })))
      .toEqual({ title: 'Original song', legacyId: false })
    expect(biliSubtitleHints(track({ name: 42, audio_id: 170001 })))
      .toEqual({ title: '42', legacyId: false })
  })

  it('looks a renamed song up by the name it had before', () => {
    expect(biliSubtitleHints(track({ customName: 'mine', originalName: 'P2' })).title).toBe('P2')
    expect(biliSubtitleHints(track({ customName: 'mine', original_name: 'P2' })).title).toBe('P2')
  })

  it('falls back to the track title and flags the legacy packed id without a usable audio id', () => {
    expect(biliSubtitleHints(track())).toEqual({ title: 'Displayed title', legacyId: true })
    expect(biliSubtitleHints(track({ name: '   ', audioId: '  ', audio_id: Number.NaN })))
      .toEqual({ title: 'Displayed title', legacyId: true })
    expect(biliSubtitleHints(track({ name: { text: 'song' }, audioId: Number.POSITIVE_INFINITY, audio_id: null })))
      .toEqual({ title: 'Displayed title', legacyId: true })
  })
})
