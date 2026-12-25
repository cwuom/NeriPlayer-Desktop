// @vitest-environment happy-dom
import { createPinia, setActivePinia } from 'pinia'
import { nextTick } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import type { InstalledMod, ModLook, ModScheduledLook } from '@/modules/mods/types'

const { reportToMod, setThemeOverride } = vi.hoisted(() => ({ reportToMod: vi.fn(async () => {}), setThemeOverride: vi.fn() }))
vi.mock('@/modules/mods/api', () => ({
  reportToMod, connectMods: vi.fn(), listMods: vi.fn(), setBusyMods: vi.fn(), setModLanguage: vi.fn(),
}))
vi.mock('@/utils/themeColor', () => ({ setThemeOverride }))

const saved = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => { saved.set(key, value) },
  removeItem: (key: string) => { saved.delete(key) },
})
const { default: i18n, setLocale } = await import('@/i18n')
const { useModsStore } = await import('@/stores/mods')
const { useToastStore } = await import('@/stores/toast')
const { installModLook, useModLookStore } = await import('../look')

const plain: ModLook = { background: null, effects: {}, texts: {}, icons: {}, theme: null, coverMotion: null }
const snow = { snow: { shader: 'x', slot: 'player.overlay', uniforms: null, alpha: 1 } }

function lookMod(look: Partial<ModLook>, schedule: ModScheduledLook[] = [], over: Partial<InstalledMod> = {}): InstalledMod {
  return modOf({
    id: 'm', allowed: ['ui.effect', 'ui.theme', 'ui.text', 'ui.icon'],
    contributions: { ui: { ...plain, ...look, schedule } }, over: { activatedAt: 1, ...over },
  })
}

describe('look of mods', () => {
  let stop: () => void
  beforeEach(() => {
    saved.clear()
    vi.useFakeTimers({ now: new Date(2026, 11, 24, 23, 59, 0) })
    setActivePinia(createPinia())
    setLocale('en', false)
    reportToMod.mockClear()
    setThemeOverride.mockClear()
    stop = installModLook()
  })
  afterEach(() => {
    stop()
    vi.useRealTimers()
  })
  const show = async (...mods: InstalledMod[]) => {
    useModsStore().mods = mods
    await nextTick()
  }

  it('touches nothing without mods', async () => {
    await show()
    expect(saved.size).toBe(0)
    expect(vi.getTimerCount()).toBe(0)
    expect(setThemeOverride.mock.calls).toEqual([[null]])
  })

  it('changes texts in the current language and brings them back', async () => {
    await show(lookMod({ texts: { en: { library_title: 'My shelf | 1' }, zh: { library_title: '架子' } } }))
    await vi.waitFor(() => expect(i18n.global.t('library.title')).toBe('My shelf | 1'))
    setLocale('zh-CN', false)
    await vi.waitFor(() => expect(i18n.global.t('library.title')).toBe('架子'))
    setLocale('en', false)
    await show()
    expect(i18n.global.t('library.title')).not.toContain('shelf')
    setLocale('zh-CN', false)
    expect(i18n.global.t('library.title')).toBe('音乐库')
  })

  it('switches at midnight', async () => {
    const day: ModScheduledLook = { ...plain, dates: [{ from: '12-25', to: null }], theme: { color: '#ff0000', followCover: false } }
    await show(lookMod({}, [day]))
    expect(setThemeOverride).toHaveBeenLastCalledWith(null)
    await vi.advanceTimersByTimeAsync(62_000)
    expect(setThemeOverride).toHaveBeenLastCalledWith({ seed: [255, 0, 0], followCover: false })
    await show()
    expect(vi.getTimerCount()).toBe(0)
  })

  it('keeps the same look when the list was only read again', async () => {
    await show(lookMod({ effects: snow }))
    const look = useModLookStore()
    const before = look.appearance
    await show(lookMod({ effects: snow }))
    expect(look.appearance).toBe(before)
  })

  it('turns a slow effect off, tells the user and tries again when the mod was turned on again', async () => {
    await show(lookMod({ effects: snow }))
    const look = useModLookStore()
    const [effect] = look.appearance.layers
    expect(look.beginTrial(effect)).toBe(true)
    look.stopSlowEffect(effect)
    look.endTrial(effect)
    expect(look.appearance.layers).toEqual([])
    expect(reportToMod).toHaveBeenCalledWith('m', 'e', 'effect snow stopped: it kept dropping frames')
    expect(useToastStore().messages.map(({ text }) => text).join()).toContain('Test')
    await show(lookMod({ effects: snow }, [], { activatedAt: 2 }))
    expect(look.appearance.layers).toHaveLength(1)
  })

  it('leaves an effect off when the app went away during its trial', async () => {
    await show(lookMod({ effects: snow }))
    useModLookStore().beginTrial(useModLookStore().appearance.layers[0])
    stop()
    setActivePinia(createPinia())
    stop = installModLook()
    await show(lookMod({ effects: snow }))
    expect(useModLookStore().appearance.layers).toEqual([])
    expect(reportToMod).toHaveBeenCalledWith('m', 'e', 'effect snow stopped: the app closed while it was on trial')
  })

  it('does not blame an effect for closing the window', async () => {
    await show(lookMod({ effects: snow }))
    const look = useModLookStore()
    look.beginTrial(look.appearance.layers[0])
    window.dispatchEvent(new Event('pagehide'))
    expect(look.isOnTrial(look.appearance.layers[0])).toBe(false)
  })

  it('mentions a limit only once', async () => {
    const look = useModLookStore()
    look.mention('m', 'a')
    look.mention('m', 'a')
    expect(reportToMod).toHaveBeenCalledTimes(1)
  })
})
