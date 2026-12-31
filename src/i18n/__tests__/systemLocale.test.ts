import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null), isTauri: () => false }))

const cases = [
  ['zh-TW', 'zh-TW'], ['zh-HK', 'zh-TW'], ['zh-MO', 'zh-TW'], ['zh-Hant', 'zh-TW'], ['zh-Hant-TW', 'zh-TW'], ['zh-Hant-HK', 'zh-TW'],
  ['zh', 'zh-CN'], ['zh-CN', 'zh-CN'], ['zh-SG', 'zh-CN'], ['zh-Hans-HK', 'zh-CN'],
  ['ja-JP', 'ja'], ['en-GB', 'en'], ['de', 'en'],
]

async function firstStart(language: string, stored: string | null = null) {
  vi.resetModules()
  vi.stubGlobal('navigator', { language })
  vi.stubGlobal('localStorage', { getItem: (key: string) => (key === 'locale' ? stored : null), setItem: () => {}, removeItem: () => {} })
  const shown = (await import('@/i18n')).default.global.locale.value
  // 设置的默认值要和第一次显示的语言一致
  const { createPinia, setActivePinia } = await import('pinia')
  setActivePinia(createPinia())
  expect((await import('@/stores/settings')).useSettingsStore().locale).toBe(shown)
  return shown
}

afterEach(() => { vi.unstubAllGlobals() })

describe('language of the first start', () => {
  it.each(cases)('a system in %s starts in %s', async (system, expected) => {
    expect(await firstStart(system)).toBe(expected)
  })

  it('keeps the language chosen earlier', async () => {
    expect(await firstStart('zh-HK', 'zh-CN')).toBe('zh-CN')
  })
})
