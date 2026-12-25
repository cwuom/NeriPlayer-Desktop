import { afterEach, describe, expect, it, vi } from 'vitest'
import { alignCss, boxCss, colorCss, fillOf, inkOn, inkVariables, stackJustifyCss } from '../css'
import { parseColor, PLAIN_STYLE, readStyle } from '../styles'
import { modOf } from '../../__tests__/fixtures'
import { packedPicture } from '../pictures'

const color = (value: unknown) => parseColor(String(value))
const css = (style: Record<string, unknown>) => boxCss(readStyle(style, PLAIN_STYLE, color))

afterEach(() => vi.unstubAllGlobals())

describe('colours', () => {
  it('reads theme names and hex colours', () => {
    expect(colorCss(parseColor('primary')!)).toBe('var(--md-primary)')
    expect(colorCss(parseColor('surfaceContainerHigh')!)).toBe('var(--md-surface-container-high)')
    expect(colorCss(parseColor('onBackground')!)).toBe('var(--md-on-surface)')
    expect(colorCss(parseColor('#4F6BED')!)).toBe('rgba(79, 107, 237, 1)')
    expect(colorCss(parseColor('#804F6BED')!)).toBe('rgba(79, 107, 237, 0.502)')
  })

  it('takes an alpha', () => {
    expect(colorCss(parseColor('primary/0.4')!)).toBe('color-mix(in srgb, var(--md-primary) 40%, transparent)')
    expect(colorCss(parseColor('transparent/0.5')!)).toBe('transparent')
  })

  it('refuses anything else', () => {
    for (const text of ['red', 'primary/2', 'primary/x', '#fff', 'url(x)', 'primary;color:red']) expect(parseColor(text)).toBeNull()
  })

  it('falls back where colours cannot be mixed', () => {
    vi.stubGlobal('CSS', { supports: () => false })
    expect(colorCss(parseColor('primary/0.2')!)).toBe('rgba(127, 127, 127, 0.2)')
    expect(colorCss(parseColor('primary/0.8')!)).toBe('var(--md-primary)')
  })

  it('picks a readable ink', () => {
    expect(inkOn(parseColor('primary'))).toBe('var(--md-on-primary)')
    expect(inkOn(parseColor('tertiaryContainer'))).toBe('var(--md-on-tertiary-container)')
    expect(inkOn(parseColor('surfaceContainer'))).toBe('var(--md-on-surface)')
    expect(inkOn(parseColor('primary/0.2'))).toBeNull()
    expect(inkOn(parseColor('#ffffff'))).toBe('rgb(0, 0, 0)')
    expect(inkOn(parseColor('#101010'))).toBe('rgb(255, 255, 255)')
    expect(inkOn(null)).toBeNull()
  })
})

describe('boxes', () => {
  it('writes sizes, corners and edges', () => {
    expect(css({ padding: [6, 14], corner: 'full', width: 'fill', height: '50%', ratio: 2 })).toEqual({
      padding: '6px 14px 6px 14px', borderRadius: '9999px 9999px 9999px 9999px', overflow: 'hidden', width: '100%', height: '50%', aspectRatio: '2',
    })
    expect(css({ padding: { left: 4, vertical: 2 }, width: 80 })).toEqual({ padding: '2px 0px 2px 4px', width: '80px', flexShrink: 0 })
  })

  it('moves without pushing others away', () => {
    expect(css({ offset: [18, 20], rotate: -14, scale: 1.04, alpha: 0.5, blur: 18 })).toEqual({
      transform: 'translate(18px, 20px) rotate(-14deg) scale(1.04)', opacity: 0.5, filter: 'blur(9px)',
    })
  })

  it('paints', () => {
    expect(css({ gradient: ['primary', 'tertiary'], border: 2, shadow: 6 })).toEqual({
      backgroundImage: 'linear-gradient(180deg, var(--md-primary), var(--md-tertiary))',
      boxShadow: 'inset 0 0 0 2px var(--md-outline-variant), 0 2px 10px rgba(0, 0, 0, 0.18)',
    })
    expect(css({ gradient: { colors: ['primary', 'error'], angle: 0 }, border: { width: 1, color: 'primary' } })).toMatchObject({
      backgroundImage: 'linear-gradient(90deg, var(--md-primary), var(--md-error))', boxShadow: 'inset 0 0 0 1px var(--md-primary)',
    })
  })

  it('keeps wild numbers in bounds', () => {
    const style = readStyle({ padding: 9_999, width: 1e9, scale: 99, shadow: -4, corner: [1, 2], gradient: ['primary'], offset: [1] }, PLAIN_STYLE, color)
    expect(style).toMatchObject({ padding: { top: 200 }, width: { px: 2_000 }, scale: 4, shadow: 0, corners: [], gradient: null, offset: [0, 0] })
    expect(css({ width: 'wrap' })).toEqual({})
    expect(readStyle('caption', PLAIN_STYLE, color)).toBe(PLAIN_STYLE)
  })

  it('knows where things go', () => {
    expect([alignCss('end'), stackJustifyCss('between'), stackJustifyCss('end')]).toEqual(['flex-end', 'center', 'end'])
    expect(fillOf(readStyle({ gradient: ['primary', 'tertiary', 'error'] }, PLAIN_STYLE, color))?.role).toBe('tertiary')
    const { color: ink, '--page-ink': shared } = inkVariables(readStyle({ color: 'primary' }, PLAIN_STYLE, color))
    expect([ink, shared]).toEqual(['var(--md-on-primary)', 'var(--md-on-primary)'])
    expect(inkVariables(PLAIN_STYLE)).toEqual({})
  })
})

describe('pictures of a package', () => {
  const mod = modOf({ over: { files: ['mod.js', 'assets/封面 1.png'] } })

  it('has an address of its own', () => {
    vi.stubGlobal('navigator', { userAgent: 'Macintosh' })
    expect(packedPicture(mod, './assets/封面 1.png')).toBe(`neri-mod://localhost/com.example.test/${'a'.repeat(16)}/assets/${encodeURIComponent('封面 1.png')}`)
    vi.stubGlobal('navigator', { userAgent: 'Windows NT 10.0' })
    expect(packedPicture(mod, 'assets/封面 1.png')).toMatch(/^http:\/\/neri-mod\.localhost\//)
  })

  it('only knows pictures that are there', () => {
    for (const path of ['mod.js', 'assets/other.png', 'https://example.com/a.png', '']) expect(packedPicture(mod, path)).toBe('')
  })
})
