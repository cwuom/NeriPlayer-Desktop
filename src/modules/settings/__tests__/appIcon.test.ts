import { existsSync, readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { APP_ICONS, appIconUrl, normalizeAppIcon } from '../appIcon'
import zhCN from '@/i18n/zh-CN.json'

describe('app icon', () => {
  it('falls back to the classic icon for anything it does not know', () => {
    expect(normalizeAppIcon('vinyl')).toBe('vinyl')
    for (const value of ['', 'Vinyl', 'custom', null, 3]) expect(normalizeAppIcon(value)).toBe('classic')
  })

  it('has a picture, a name and a description for every icon', () => {
    const texts = zhCN.settings as Record<string, string>
    for (const icon of APP_ICONS) {
      expect(existsSync(`public${appIconUrl(icon)}`), icon).toBe(true)
      expect(texts[`app_icon_${icon}`], icon).toBeTruthy()
      expect(texts[`app_icon_${icon}_desc`], icon).toBeTruthy()
    }
  })

  // 名单不一致时后端会把选择改回经典，看起来像是点了没反应
  it('lists the same icons as the backend', () => {
    const source = readFileSync('src-tauri/src/app_icon.rs', 'utf8')
    const listed = [...source.match(/^presets!\(([^)]*)\)/m)![1].matchAll(/"([a-z]+)"/g)].map(match => match[1])
    expect(['classic', ...listed]).toEqual([...APP_ICONS])
  })
})
