import { readdirSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { expect, it } from 'vitest'

const root = resolve(__dirname, '../../..')
const page = (file: string) => readFileSync(join(root, file), 'utf8')

// 铺满窗口、但不是弹层的
const NOT_A_DIALOG = new Set(['play-overlay', 'm3u-drop-overlay', 'np-mod-overlay'])

it('playback shortcuts know every overlay that can cover the page', () => {
  const known = /isOverlayOpen: \(\) => document\.querySelector\(\s*'([^']+)'/.exec(page('App.vue'))![1]
    .split(',').map(name => name.trim().slice(1))
  const overlays = readdirSync(root, { recursive: true, encoding: 'utf8' })
    .filter(file => file.endsWith('.vue'))
    .flatMap(file => [...page(file).matchAll(/\sclass="([\w-]+-overlay|cover-preview)"/g)].map(match => match[1]))
    .filter(name => !NOT_A_DIALOG.has(name))
  expect(new Set(overlays).size).toBeGreaterThan(8)
  expect([...new Set(overlays)].filter(name => !known.includes(name))).toEqual([])
})
