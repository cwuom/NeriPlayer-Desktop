import { describe, expect, it } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import { logLine } from '../logText'
import { manifestIcon, modByline, modHue, modInitial } from '../looks'

describe('the look of a mod in the list', () => {
  it('takes only the hue of the declared color', () => {
    expect(modHue({ id: 'a', color: '#FF0000' })).toBe(0)
    expect(modHue({ id: 'a', color: '#8000FF00' })).toBe(120)
    expect(modHue({ id: 'a', color: '#0000ff' })).toBe(240)
    expect(modHue({ id: 'a', color: '#FF00FF' })).toBe(300)
    expect(modHue({ id: 'a', color: '#777777' })).toBe(0)
  })

  it('always gives the same id the same hue', () => {
    const hue = modHue({ id: 'com.example.a', color: 'red' })
    expect(modHue({ id: 'com.example.a', color: '' })).toBe(hue)
    expect(modHue({ id: 'com.example.b', color: '' })).not.toBe(hue)
    expect(hue).toBeGreaterThanOrEqual(0)
    expect(hue).toBeLessThan(360)
  })

  it('uses the first letter without an icon', () => {
    expect([modInitial('  lofi'), modInitial('「落樱」'), modInitial('♡')]).toEqual(['L', '落', '♪'])
  })

  it('reads filled and stroked icons and refuses anything else', () => {
    expect(manifestIcon('M1 2L3 4Z')?.layers[0]).toMatchObject({ path: 'M1 2L3 4Z', evenOdd: true })
    expect(manifestIcon('stroke=1.8 M1 2L3 4')?.layers[0]).toMatchObject({ path: 'M1 2L3 4', stroke: 1.8, evenOdd: false })
    expect(manifestIcon('')).toBeNull()
    expect(manifestIcon('M1 2"><script>')).toBeNull()
  })

  it('names the author and the version, or the id', () => {
    const { manifest } = modOf()
    expect(modByline({ ...manifest, author: 'A', version: '1' }, 'LX')).toBe('A · 1')
    expect(modByline({ ...manifest, author: '', version: '', kind: 'lx' }, 'LX')).toBe('LX')
    expect(modByline({ ...manifest, author: '', version: '' }, 'LX')).toBe('com.example.test')
  })

  it('writes one line per log entry', () => {
    const at = new Date(2026, 0, 2, 3, 4, 5).getTime()
    expect(logLine({ sequence: 1, at, level: 'e', message: 'boom' })).toBe('03:04:05 E boom')
  })
})
