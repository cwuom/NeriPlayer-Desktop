import { describe, expect, it } from 'vitest'
import type { LyricLine, TrackInfo } from '@/types/track'
import { loadLyricsSingleFlight } from '@/modules/lyrics/lyricsRequest'

const track: TrackInfo = {
  id: 'youtube:abc', title: 'Signal', artist: 'Artist', album: '', durationMs: 200_000, coverUrl: '', audioUrl: '',
}

function pending() {
  let resolve!: (lines: LyricLine[]) => void
  const promise = new Promise<LyricLine[]>((done) => { resolve = done })
  return { promise, resolve }
}

describe('loadLyricsSingleFlight', () => {
  it('does not hand an automatic request started under another word-timed preference to a new load', async () => {
    const lineTimed = pending()
    const first = loadLyricsSingleFlight(track, () => lineTimed.promise, 'baseline', { preferWordTimed: false })
    const wordTimed = loadLyricsSingleFlight(track, async () => [], 'baseline', { preferWordTimed: true })
    expect(wordTimed).not.toBe(first)
    expect(loadLyricsSingleFlight(track, () => Promise.reject(new Error('duplicate')), 'baseline', { preferWordTimed: false }))
      .toBe(first)
    lineTimed.resolve([])
    await Promise.all([first, wordTimed])
  })

  it('keeps requests without settings and word upgrades on their own keys', async () => {
    const baseline = pending()
    const plain = loadLyricsSingleFlight(track, () => baseline.promise)
    expect(loadLyricsSingleFlight(track, () => Promise.reject(new Error('duplicate')))).toBe(plain)
    const upgrade = loadLyricsSingleFlight(track, async () => [], 'word-timed')
    expect(upgrade).not.toBe(plain)
    expect(loadLyricsSingleFlight(track, async () => [], 'baseline', { preferWordTimed: true })).not.toBe(plain)
    baseline.resolve([])
    await Promise.all([plain, upgrade])
  })
})
