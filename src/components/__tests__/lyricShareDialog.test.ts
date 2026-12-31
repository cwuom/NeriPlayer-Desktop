// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import en from '@/i18n/en.json'
import type { LyricLine } from '@/types/track'
import LyricShareDialog from '../LyricShareDialog.vue'

const writeText = vi.hoisted(() => vi.fn(async (_text: string) => undefined))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText }))
const native = vi.hoisted(() => ({
  invoke: vi.fn(async (_command: string, _args?: unknown) => undefined),
  save: vi.fn<() => Promise<string | null>>(),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: native.invoke }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: native.save }))
const song = vi.hoisted(() => ({ lines: [] as LyricLine[] }))
const track = { id: 'netease:1', title: 'AC/DC: live', artist: 'artist', audioUrl: '', source: 'netease' }
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ currentTrack: track }) }))
vi.mock('@/stores/currentLyrics', () => ({ useCurrentLyricsStore: () => song }))
vi.mock('@/stores/lyricOffset', () => ({ useLyricOffsetStore: () => ({ effectiveOffsetMs: () => 1000 }) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ appIcon: 'classic' }) }))
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => toast }))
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
  song.lines = []
  for (const mock of [native.invoke, native.save, toast.success, toast.error]) mock.mockReset()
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

  describe('export as LRC', () => {
    const exportButton = () => document.querySelector<HTMLButtonElement>('[aria-label="Export as LRC"]')
    const wordTimed: LyricLine[] = [
      { startMs: 1000, durationMs: 1500, text: '云和', translation: 'Cloud', words: [{ startMs: 1000.4, durationMs: 500, text: '云' }, { startMs: 1500, durationMs: 1000, text: '和' }] },
      { startMs: 4000, durationMs: 1000, text: 'Ordinary line', words: [] },
    ]

    async function pressExport() {
      exportButton()!.click()
      await nextTick()
      await vi.waitFor(() => expect(exportButton()?.disabled ?? false).toBe(false))
      await settle()
    }

    it('is offered only for lyrics with word times, like on Android', async () => {
      song.lines = [wordTimed[1]]
      await open()
      expect(exportButton()).toBeNull()
    })

    it('writes the whole song with the offset it is played with', async () => {
      song.lines = wordTimed
      native.save.mockResolvedValue('/music/song.lrc')
      await open()
      await pressExport()
      expect(native.save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: 'AC-DC- live.lrc' }))
      expect(native.invoke).toHaveBeenCalledExactlyOnceWith('export_lyrics_lrc', {
        path: '/music/song.lrc',
        offsetMs: 1000,
        lines: [
          { start_ms: 1000, duration_ms: 1500, text: '云和', words: [{ start_ms: 1000, duration_ms: 500, text: '云' }, { start_ms: 1500, duration_ms: 1000, text: '和' }] },
          { start_ms: 4000, duration_ms: 1000, text: 'Ordinary line', words: [] },
        ],
      })
      expect(toast.success).toHaveBeenCalledWith('LRC exported')
      expect(exportButton()).toBeNull()
    })

    it('stays open without a message when cancelled and reports a failed write', async () => {
      song.lines = wordTimed
      native.save.mockResolvedValue(null)
      await open()
      await pressExport()
      expect(native.invoke).not.toHaveBeenCalled()
      expect(toast.success).not.toHaveBeenCalled()

      native.save.mockResolvedValue('/music/song.lrc')
      native.invoke.mockRejectedValue(new Error('disk full'))
      await pressExport()
      expect(toast.error).toHaveBeenCalledWith('Could not export LRC')
      expect(exportButton()).not.toBeNull()
    })
  })
})
