import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

const read = (path: string) => readFileSync(path, 'utf8')
const lines = (path: string) => read(path).split('\n').filter(Boolean)

function sources(folder: string): string[] {
  return readdirSync(folder).flatMap((name) => {
    const path = join(folder, name)
    if (statSync(path).isDirectory()) return name === '__tests__' ? [] : sources(path)
    return /\.(ts|vue)$/.test(name) ? [path] : []
  })
}

describe('bundled fonts', () => {
  it('have every icon the code names, otherwise its name shows up as text', () => {
    const icons = new Set(lines('scripts/fonts/symbols/all.txt'))
    const bundled = new Set(lines('scripts/fonts/symbols/used.txt'))
    const words = new Set(sources('src').flatMap(path => read(path).match(/[a-z0-9_]+/g) ?? []))
    const missing = [...words].filter(word => icons.has(word) && !bundled.has(word))
    expect(missing, 'run scripts/fonts/subset_symbols.py').toEqual([])
  })

  it('have every slice the style sheet asks for, and no whole typeface', () => {
    const slices = [...read('public/fonts/misans.css').matchAll(/url\('([^']+)'\)/g)].map(match => match[1])
    expect(slices.length).toBeGreaterThan(300)
    expect(slices.filter(path => !existsSync(join('public/fonts', path)))).toEqual([])
    const page = read('index.html')
    expect(page).toContain('/fonts/misans.css')
    expect(page).not.toMatch(/MiSans-(Regular|Medium|Semibold|Bold)\.woff2/)
  })
})
