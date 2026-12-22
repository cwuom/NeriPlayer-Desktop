import { describe, expect, it } from 'vitest'
import { IDLE_AURA, roamingAura } from '../roamingAura'
import { ROAMING_GROUPS, roamingModesOf } from '../roamingModes'

describe('roamingAura', () => {
  it('falls back to the idle colours when no station is selected', () => {
    expect(roamingAura(null)).toBe(IDLE_AURA)
  })

  it('gives every station two valid hues', () => {
    for (const mode of ROAMING_GROUPS.flatMap(group => roamingModesOf(group))) {
      for (const hue of roamingAura(mode)) {
        expect(hue, mode.id).toBeGreaterThanOrEqual(0)
        expect(hue, mode.id).toBeLessThan(360)
      }
    }
  })

  it('keeps stations of the same group apart', () => {
    for (const group of ROAMING_GROUPS) {
      const hues = roamingModesOf(group).map(mode => roamingAura(mode).join())
      expect(new Set(hues).size, group).toBe(hues.length)
    }
  })
})
