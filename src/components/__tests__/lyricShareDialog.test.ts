// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import en from '@/i18n/en.json'
import LyricShareDialog from '../LyricShareDialog.vue'

const writeText = vi.hoisted(() => vi.fn(async (_text: string) => undefined))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ currentTrack: null }) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ appIcon: 'classic' }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ success: vi.fn(), error: vi.fn() }) }))
vi.mock('@/modules/lyrics/posterCanvas', () => ({
  createPosterMeasure: () => (text: string, size: number) => text.length * size * 0.5,
  renderPoster: vi.fn(), loadPosterLogo: vi.fn(), posterToBlob: vi.fn(), writePosterToClipboard: vi.fn(),
}))

let app: App | null = null
let saved: Map<string, string>
beforeEach(() => {
  saved = new Map()
  vi.stubGlobal('localStorage', { getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => void saved.set(key, value) })
  Object.defineProperty(document, 'fonts', { configurable: true, value: { ready: Promise.resolve() } })
  writeText.mockClear()
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

async function settle() {
  for (let i = 0; i < 6; i++) await nextTick()
}

/** 40 句，每句有译文，只有第一句有音译 */
const translated = Array.from({ length: 40 }, (_, index) => ({
  index, text: `line ${index}`, translation: `translated ${index}`, roman: index === 0 ? 'roman 0' : '',
}))

async function open(lines = translated, initialIndex = 0) {
  const state = reactive({ open: false })
  app = createApp(() => h(LyricShareDialog, { open: state.open, lines, initialIndex, 'onUpdate:open': (value: boolean) => { state.open = value } }))
  app.use(createI18n({ legacy: false, locale: 'en', messages: { en } }))
  app.mount(document.body.appendChild(document.createElement('div')))
  state.open = true
  await settle()
  const button = (label: string) => [...document.querySelectorAll<HTMLButtonElement>('.lsd-dialog button')].find(item => item.textContent?.includes(label))!
  const click = async (label: string) => { button(label).click(); await settle() }
  const copied = async () => { await click('Copy selected text'); return writeText.mock.lastCall?.[0].split('\n') }
  return { button, click, copied, checked: () => document.querySelectorAll('.lsd-item.checked').length }
}

describe('LyricShareDialog', () => {
  it('copies any number of lines; only the poster stops at its row limit', async () => {
    const dialog = await open()
    expect(dialog.checked()).toBe(5)
    expect(dialog.button('Create poster').disabled).toBe(false)

    await dialog.click('Select all')
    expect(dialog.checked()).toBe(40)
    expect(dialog.button('Create poster').disabled).toBe(true)
    expect(document.querySelector('.lsd-hint')?.textContent).toContain('24')
    expect(await dialog.copied()).toHaveLength(40)

    await dialog.click('Clear')
    expect(document.querySelector('.lsd-hint')).toBeNull()
    expect(dialog.button('Copy selected text').disabled).toBe(true)
  })

  it('copies the chosen contents, shows them in the list and remembers the choice', async () => {
    const dialog = await open()
    await dialog.click('Clear')
    document.querySelector<HTMLInputElement>('.lsd-check')!.click()
    await settle()
    expect(await dialog.copied()).toEqual(['line 0'])

    await dialog.click('Translation')
    await dialog.click('Romanization')
    expect(document.querySelector('.lsd-text')?.textContent).toContain('translated 0')
    expect(await dialog.copied()).toEqual(['line 0', 'translated 0', 'roman 0'])

    await dialog.click('Original')
    await dialog.click('Romanization')
    expect(await dialog.copied()).toEqual(['translated 0'])
    // 最后一种不能再取消
    await dialog.click('Translation')
    expect(dialog.button('Translation').getAttribute('aria-pressed')).toBe('true')
    expect(saved.get('lyric-copy-parts')).toBe('translation')
  })

  it('copies the original when this song lacks the remembered contents', async () => {
    saved.set('lyric-copy-parts', 'translation')
    const dialog = await open(translated.map(line => ({ ...line, translation: '', roman: '' })))
    expect(document.querySelector('.lsd-parts')).toBeNull()
    expect(await dialog.copied()).toEqual(['line 0', 'line 1', 'line 2', 'line 3', 'line 4'])
    expect(saved.get('lyric-copy-parts')).toBe('translation')
  })
})
