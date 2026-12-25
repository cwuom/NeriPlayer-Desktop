import { describe, expect, it } from 'vitest'
import type { ModIconLayer } from '../../types'
import { glyphName, loadGlyphs } from '../glyphs'

const layer = (path: string): ModIconLayer => ({ path, alpha: 1, x: 0, y: 0, scale: 1, rotate: 0, evenOdd: false })

describe('icons by name', () => {
  it('tells a name from a drawn path', () => {
    expect(glyphName({ layers: [layer('Edit')] })).toBe('Edit')
    for (const layers of [[layer('M3 3H4Z')], [layer('Z')], [layer('Edit'), layer('M3 3H4Z')], []]) expect(glyphName({ layers })).toBeNull()
  })

  it('knows the icons of the app and nothing else', async () => {
    const find = await loadGlyphs()
    expect(find('Edit')?.layers[0]?.path).toMatch(/^M/)
    expect(find('NotThere')).toBeNull()
  })
})
