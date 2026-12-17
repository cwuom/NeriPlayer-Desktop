import { describe, expect, it } from 'vitest'
import { bandAt, spectrumBands, spectrumColorAt, spectrumHeightAt, spectrumPath } from '../moodSpectrum'
import { moodColor, type MusicMood } from '../musicMood'

const moods: Array<{ mood: MusicMood, share: number }> = [
  { mood: 'energetic', share: 0.5 },
  { mood: 'calm', share: 0.3 },
  { mood: 'sad', share: 0.2 },
]

describe('moodSpectrum', () => {
  it('fills the whole width and merges the moods past the limit into one band', () => {
    expect(spectrumBands([], 6)).toEqual([])
    expect(spectrumBands(moods, 6).at(-1)).toMatchObject({ mood: 'sad', end: 1 })
    const merged = spectrumBands(moods, 1)
    expect(merged).toEqual([{ mood: 'energetic', start: 0, end: 0.5 }, { mood: null, start: 0.5, end: 1 }])
    expect(bandAt(merged, 0.4)?.mood).toBe('energetic')
    expect(bandAt(merged, 1)?.mood).toBeNull()
  })

  it('narrows at the edges of a band and keeps a narrow band low', () => {
    const bands = spectrumBands(moods, 6)
    expect(spectrumHeightAt(bands, 0.5)).toBeCloseTo(0.3)
    expect(spectrumHeightAt(bands, 0.5 * 0.22)).toBeCloseTo(1)
    const narrow = spectrumBands([{ mood: 'energetic', share: 0.97 }, { mood: 'tense', share: 0.03 }], 6)
    expect(spectrumHeightAt(narrow, 0.97 + 0.03 * 0.22)).toBeLessThan(0.45)
  })

  it('blends neighbouring colours at the border and dims the moods that are not selected', () => {
    const bands = spectrumBands(moods, 6)
    expect(spectrumColorAt(bands, 0.25, null)).toBe(moodColor('energetic'))
    const border = spectrumColorAt(bands, 0.5, null)
    expect(border).toContain(moodColor('energetic'))
    expect(border).toContain(moodColor('calm'))
    expect(spectrumColorAt(bands, 0.25, 'energetic')).toBe(moodColor('energetic'))
    expect(spectrumColorAt(bands, 0.25, 'calm')).toContain('32%')
  })

  it('draws a closed outline that ends in points at both sides', () => {
    const path = spectrumPath([0.3, 1, 0.3], 100, 56)
    expect(path.startsWith('M0.0,28.00L50.0,0.00L100.0,28.00L')).toBe(true)
    expect(path.endsWith('Z')).toBe(true)
  })
})
