// 应用自带图标的名字。名单和手机端是同一份，用到时才读
import type { ModIcon } from '../types'

interface Glyph { key: string, outline: string }
export type GlyphLookup = (name: string) => ModIcon | null

const asIcon = (path: string): ModIcon => ({ layers: [{ path, alpha: 1, x: 0, y: 0, scale: 1, rotate: 0, evenOdd: false }] })

let known: Promise<GlyphLookup> | null = null

async function read(): Promise<GlyphLookup> {
  const { default: glyphs } = await import('@neri-core/mod/assets/mod/glyphs.json') as { default: Glyph[] }
  const outlines = new Map(glyphs.map(glyph => [glyph.key, glyph.outline]))
  return name => {
    const path = outlines.get(name)
    return path ? asIcon(path) : null
  }
}

/** 菜单和按钮的图标也可以只写名字，它会原样放在路径的位置上。路径里总有数字，名字没有 */
export function glyphName(icon: ModIcon): string | null {
  const path = icon.layers[0]?.path ?? ''
  return icon.layers.length === 1 && /^[A-Za-z]{2,}$/.test(path) ? path : null
}

/** 读不到时下次再试，这一次就当没有这个图标 */
export function loadGlyphs(): Promise<GlyphLookup> {
  known ??= read().catch(() => {
    known = null
    return () => null
  })
  return known
}
