import { describe, expect, it } from 'vitest'
import {
  isOriginalMix, karaokePresetOf, karaokeStatusKey, normalizeKaraokeSettings, type KaraokeStatus,
} from '../karaoke'

const status = (change: Partial<KaraokeStatus>): KaraokeStatus => ({
  phase: 'active', blocked: null, tier: 'standard', lighter: false, threads: 1, speed: 40, bufferedSeconds: 3, memoryMb: 115, ...change,
})

describe('karaoke settings', () => {
  it('starts with the vocals muted and falls back field by field', () => {
    const initial = { vocalLevel: 0, accompanimentLevel: 1, tier: 'ultra', mode: 'auto' }
    for (const value of [null, undefined, 'x', []]) expect(normalizeKaraokeSettings(value)).toEqual(initial)
    expect(normalizeKaraokeSettings({ vocalLevel: 9, accompanimentLevel: -1, tier: 'huge', mode: 'quality' }))
      .toEqual({ vocalLevel: 1.5, accompanimentLevel: 0, tier: 'ultra', mode: 'quality' })
    expect(normalizeKaraokeSettings({ vocalLevel: NaN, accompanimentLevel: '1', tier: 'standard', mode: 1 }))
      .toEqual({ ...initial, tier: 'standard' })
  })

  it('keeps levels on the slider grid so presets can be recognised', () => {
    const { vocalLevel } = normalizeKaraokeSettings({ vocalLevel: 0.1 + 0.2 })
    expect(vocalLevel).toBe(0.3)
    expect(karaokePresetOf({ vocalLevel, accompanimentLevel: 1 })).toBe('guide')
    expect(karaokePresetOf({ vocalLevel: 0.31, accompanimentLevel: 1 })).toBeNull()
  })

  it('needs no separation only when both levels are untouched', () => {
    expect(isOriginalMix({ vocalLevel: 1, accompanimentLevel: 1 })).toBe(true)
    expect(isOriginalMix({ vocalLevel: 1, accompanimentLevel: 0 })).toBe(false)
  })
})

describe('karaoke status line', () => {
  const mix = { vocalLevel: 0, accompanimentLevel: 1 }

  it('says off and original before anything about the engine', () => {
    expect(karaokeStatusKey(false, mix, status({ phase: 'blocked', blocked: 'format' }))).toBe('karaoke.status_off')
    expect(karaokeStatusKey(true, { vocalLevel: 1, accompanimentLevel: 1 }, status({ phase: 'preparing' }))).toBe('karaoke.status_original')
  })

  it('explains why the original is playing', () => {
    expect(karaokeStatusKey(true, mix, status({ phase: 'preparing' }))).toBe('karaoke.status_preparing')
    expect(karaokeStatusKey(true, mix, status({ phase: 'catchingUp' }))).toBe('karaoke.status_catching_up')
    expect(karaokeStatusKey(true, mix, status({ phase: 'catchingUp', tier: 'ultra' }))).toBe('karaoke.status_try_standard')
    expect(karaokeStatusKey(true, mix, status({ phase: 'blocked', blocked: 'notInstalled' }))).toBe('karaoke.blocked_not_installed')
    expect(karaokeStatusKey(true, mix, status({ phase: 'blocked', blocked: 'format' }))).toBe('karaoke.blocked_format')
    expect(karaokeStatusKey(true, mix, status({ phase: 'blocked', blocked: 'loadFailed' }))).toBe('karaoke.blocked_load_failed')
  })

  it('shows the levels otherwise', () => {
    for (const current of [null, status({}), status({ phase: 'idle' })]) {
      expect(karaokeStatusKey(true, mix, current)).toBe('karaoke.status_mix')
    }
  })
})
