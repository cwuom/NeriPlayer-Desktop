import { describe, expect, it } from 'vitest'
import { muteToggledVolume } from '../volume'

describe('mute button', () => {
  it('returns to the level from before muting', () => {
    expect(muteToggledVolume(0.35)).toBe(0)
    expect(muteToggledVolume(0)).toBe(0.35)
    expect(muteToggledVolume(0.8)).toBe(0)
    expect(muteToggledVolume(0)).toBe(0.8)
  })
})
