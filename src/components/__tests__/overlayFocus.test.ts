// @vitest-environment happy-dom
// 盖住页面的面板：焦点进得去、Tab 出不来、关掉以后回到打开它的按钮
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia } from 'pinia'
import { createApp, h, nextTick, ref, type App, type Component } from 'vue'
import { createI18n } from 'vue-i18n'
import en from '@/i18n/en.json'
import AddToPlaylistDialog from '../AddToPlaylistDialog.vue'
import CommentsPanel from '../CommentsPanel.vue'
import ListenTogetherPanel from '../ListenTogetherPanel.vue'
import LyricShareDialog from '../LyricShareDialog.vue'
import QueuePanel from '../QueuePanel.vue'
import HomePanel from '../home/HomePanel.vue'
import CoverPreview from '../now-playing/CoverPreview.vue'
import SettingsDialogs from '../settings/SettingsDialogs.vue'

vi.hoisted(() => { vi.stubGlobal('localStorage', { getItem: () => null, setItem() {}, removeItem() {} }) })
vi.mock('@tauri-apps/api/core', () => ({ invoke: async () => [], convertFileSrc: (path: string) => path, isTauri: () => false }))
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/modules/lyrics/posterCanvas', () => ({
  createPosterMeasure: () => () => 0, renderPoster() {}, loadPosterLogo() {}, posterToBlob() {}, writePosterToClipboard() {},
}))
vi.mock('@/components/mods/app/ModContextMenu.vue', () => ({ default: { render: () => null } }))

const open = ref(false)
let app: App | null = null
const focused = () => document.activeElement as HTMLElement
const settle = async () => { for (let i = 0; i < 6; i++) await nextTick() }
const element = (id: string) => document.getElementById(id)!

/** 设置分区的 composable 只有开关要紧，其余字段给空的 ref */
const section = (fields: Record<string, unknown> = {}) => new Proxy(fields, {
  get: (known, key) => typeof key === 'symbol' || key.startsWith('__v_') ? undefined : known[key] ??= ref(''),
}) as never

const overlays: Array<[string, () => ReturnType<typeof h> | null]> = [
  ['add to playlist', () => h(AddToPlaylistDialog, { open: open.value })],
  ['comments', () => h(CommentsPanel, { open: open.value, track: null })],
  ['listen together', () => h(ListenTogetherPanel, { open: open.value })],
  ['lyric share', () => h(LyricShareDialog, { open: open.value, lines: [{ index: 0, text: 'a', translation: '', roman: '' }], initialIndex: 0 })],
  ['queue', () => open.value ? h(QueuePanel) : null],
  ['home panel', () => h(HomePanel as Component, { open: open.value, title: 'Customize' }, { default: () => [h('button'), h('button')] })],
  ['cover preview', () => h(CoverPreview, { open: open.value, src: 'https://a/b.jpg' })],
  ['WebDAV settings', () => h(SettingsDialogs, {
    sync: section({ showWebDavDialog: open }), accounts: section(), network: section(), downloads: section(),
  })],
]

function pressTab(shiftKey = false) {
  const event = new KeyboardEvent('keydown', { key: 'Tab', shiftKey, bubbles: true, cancelable: true })
  focused().dispatchEvent(event)
  return event
}

beforeEach(() => {
  open.value = false
  // happy-dom 不排版，默认没有可见区域
  vi.spyOn(Element.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  Object.defineProperty(document, 'fonts', { configurable: true, value: { ready: Promise.resolve() } })
})

afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.restoreAllMocks()
})

describe('focus in the panels that cover the page', () => {
  it.each(overlays)('%s', async (_name, render) => {
    app = createApp({ render: () => [h('button', { id: 'opener' }), render(), h('button', { id: 'behind' })] })
    app.use(createPinia()).use(createI18n({ legacy: false, locale: 'en', messages: { en } }))
    app.mount(document.body.appendChild(document.createElement('div')))
    await settle()

    element('opener').focus()
    open.value = true
    await settle()
    const dialog = focused().closest('[role="dialog"]')
    expect(dialog?.getAttribute('aria-modal')).toBe('true')
    expect(dialog?.getAttribute('aria-label')).toBeTruthy()

    const visited = new Set<HTMLElement>()
    for (let i = 0; i < 30; i++) {
      expect(pressTab(i >= 15).defaultPrevented).toBe(true)
      expect(dialog!.contains(focused())).toBe(true)
      visited.add(focused())
    }
    expect(visited.size).toBeGreaterThan(0)

    open.value = false
    await settle()
    expect(focused()).toBe(element('opener'))
  })
})
