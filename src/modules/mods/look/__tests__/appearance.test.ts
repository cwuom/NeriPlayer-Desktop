import { describe, expect, it } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import type { InstalledMod, ModEffect, ModIcon, ModLook, ModPermissionId, ModScheduledLook } from '../../types'
import { appearanceOf, fingerprint, hasSchedule, PLAIN_LOOK, textsFor } from '../appearance'
import { parseModColor, modColorToCss } from '../colors'
import { isActiveOn, localDay, msToNextDay } from '../dates'
import { modLanguages } from '../languages'
import { PLAIN_TUNING, tunedColors, tuningOf } from '../tuning'

const ALL: ModPermissionId[] = ['ui.background', 'ui.effect', 'ui.icon', 'ui.theme', 'ui.text']
const TODAY = '2026-12-25'
const plain: ModLook = { background: null, effects: {}, texts: {}, icons: {}, theme: null, coverMotion: null }
const effect = (slot: string, shader = slot): ModEffect => ({ shader, slot, uniforms: null, alpha: 1 })
const icon = (path: string): ModIcon => ({
  layers: [{ path, alpha: 1, evenOdd: false, x: 0, y: 0, rotate: 0, scale: 1 }],
})
const shaded = (shader: string | null) =>
  ({ shader, uniforms: null, speed: 2, reactivity: null, saturation: null, brightness: null, colors: null })

function lookMod(id: string, activatedAt: number, look: Partial<ModLook>, schedule: ModScheduledLook[] = [], allowed = ALL): InstalledMod {
  return modOf({ id, allowed, contributions: { ui: { ...plain, ...look, schedule } }, over: { activatedAt } })
}
const appearance = (...mods: InstalledMod[]) => appearanceOf(mods, new Set(), TODAY)

describe('merging', () => {
  it('is the plain look without a running mod', () => {
    expect(appearance()).toBe(PLAIN_LOOK)
    const off = lookMod('a', 1, { theme: { color: '#ff0000', followCover: true } })
    off.running = false
    expect(appearance(off)).toBe(PLAIN_LOOK)
  })

  it('lets the mod that was turned on last win', () => {
    const first = lookMod('a', 1, {
      theme: { color: '#ff0000', followCover: true }, icons: { 'nav.home': icon('a'), 'nav.library': icon('a') },
      texts: { en: { nav_home: 'A', nav_library: 'A' } }, effects: { ripple: effect('player.cover', 'a') },
    })
    const last = lookMod('b', 2, {
      theme: { color: '00ff00', followCover: false }, icons: { 'nav.home': icon('b') }, texts: { en: { nav_home: 'B' } },
      effects: { ripple: effect('player.cover', 'b') },
    })
    const merged = appearance(first, last)
    expect(merged.theme?.color).toBe('00ff00')
    expect(merged.icons['nav.home'].layers[0].path).toBe('b')
    expect(merged.icons['nav.library'].layers[0].path).toBe('a')
    expect(merged.texts).toEqual({ en: { nav_home: 'B', nav_library: 'A' } })
    expect(merged.cover).toMatchObject({ modId: 'b', id: 'ripple' })
  })

  it('skips what is not allowed or not usable', () => {
    const look: Partial<ModLook> = {
      theme: { color: 'red', followCover: true }, icons: { 'nav.home': icon('a') }, texts: { en: { a: 'A' } },
      effects: { snow: effect('player.overlay') }, background: shaded('x'),
      coverMotion: { style: 'flip', always: true, stiffness: null, damping: null, top: null, poses: [] },
    }
    expect(appearance(lookMod('a', 1, look, [], []))).toEqual(PLAIN_LOOK)
    expect(appearance(lookMod('a', 1, look)).theme).toBeNull()
    expect(appearance(lookMod('a', 1, look)).coverMotion?.style).toBe('flip')
  })

  it('draws at most three layers', () => {
    const effects = Object.fromEntries(['a', 'b', 'c', 'd'].map((id, index) => [id, effect(index % 2 ? 'player.overlay' : 'player.backdrop', id)]))
    expect(appearance(lookMod('m', 1, { effects })).layers.map(({ id }) => id)).toEqual(['a', 'b', 'c'])
  })

  it('leaves out stopped effects and keeps the settings of a stopped background', () => {
    const mod = lookMod('m', 1, { effects: { snow: effect('player.overlay'), rain: effect('player.overlay', 'rain') }, background: shaded('sky') })
    const before = appearance(mod)
    const stopped = new Set([before.layers[0].key, before.background!.shader!.key])
    const after = appearanceOf([mod], stopped, TODAY)
    expect(after.layers.map(({ id }) => id)).toEqual(['rain'])
    expect(after.background).toMatchObject({ shader: null, background: { shader: null, speed: 2 } })
  })

  it('knows a changed shader as a new effect', () => {
    expect(fingerprint('a')).toBe(fingerprint('a'))
    expect(fingerprint('a')).not.toBe(fingerprint('b'))
  })
})

describe('schedule', () => {
  const christmas: ModScheduledLook = { ...plain, dates: [{ from: '12-24', to: '12-25' }], theme: { color: '#0000ff', followCover: false } }

  it('puts the look of the day above the usual one', () => {
    const mod = lookMod('a', 1, { theme: { color: '#ff0000', followCover: true }, icons: { 'nav.home': icon('a') } }, [christmas])
    expect(hasSchedule([mod])).toBe(true)
    expect(appearance(mod).theme?.color).toBe('#0000ff')
    expect(appearance(mod).icons['nav.home']).toBeTruthy()
    expect(appearanceOf([mod], new Set(), '2026-12-26').theme?.color).toBe('#ff0000')
  })

  it('reads dates with and without a year, also across the new year', () => {
    expect(isActiveOn([{ from: '2026-12-25', to: null }], TODAY)).toBe(true)
    expect(isActiveOn([{ from: '2025-12-25', to: null }], TODAY)).toBe(false)
    const newYear = [{ from: '12-31', to: '01-01' }]
    expect(['2026-12-31', '2027-01-01', '2027-01-02'].map(day => isActiveOn(newYear, day))).toEqual([true, true, false])
  })

  it('waits until just after midnight', () => {
    expect(localDay(new Date(2026, 0, 5))).toBe('2026-01-05')
    expect(msToNextDay(new Date(2026, 11, 25, 23, 59, 59))).toBe(2000)
  })
})

describe('languages', () => {
  it('borrows English only below the texts for everyone', () => {
    const texts = { '*': { a: 'all', b: 'all', c: 'all' }, en: { a: 'en', d: 'en' }, zh: { b: 'zh', c: 'zh' }, 'zh-TW': { c: 'tw' } }
    expect(textsFor(texts, 'zh-TW')).toEqual({ a: 'all', b: 'zh', c: 'tw' })
    expect(textsFor(texts, 'ja')).toEqual({ a: 'all', b: 'all', c: 'all', d: 'en' })
    expect(textsFor(texts, 'en')).toMatchObject({ a: 'en', b: 'all' })
    expect(modLanguages('ja')[0]).toBe('ja')
  })
})

describe('colours of the built-in background', () => {
  it('reads both ways to write a colour', () => {
    expect(parseModColor('#FF8000')).toEqual([1, 128 / 255, 0, 1])
    expect(parseModColor('#00ffffff')).toEqual([1, 1, 1, 0])
    expect(parseModColor('orange')).toBeNull()
    expect(modColorToCss('#80102030')).toBe('rgba(16, 32, 48, 0.502)')
    expect(modColorToCss('x')).toBeNull()
  })

  it('stays within limits and repeats too few colours', () => {
    expect(tuningOf(null)).toBe(PLAIN_TUNING)
    const tuning = tuningOf({ shader: null, uniforms: null, speed: 9, reactivity: null, saturation: -2, brightness: 0.1, colors: ['#ff0000', 'no', '#0000ff'] })
    expect(tuning).toMatchObject({ speed: 3, reactivity: 1, saturation: -0.5, brightness: 0.1 })
    const points = [[0, 0, 0, 1], [0, 0, 0, 0.5], [0, 0, 0, 1]]
    expect(tunedColors(tuning, points)).toEqual([[1, 0, 0, 1], [0, 0, 1, 0.5], [1, 0, 0, 1]])
    expect(tunedColors(PLAIN_TUNING, points)).toBe(points)
  })
})
