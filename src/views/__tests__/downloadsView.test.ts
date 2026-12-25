// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, type App } from 'vue'
import type { ActiveDownloadTask, DownloadedTrack } from '@/stores/download'
import DownloadsView from '../DownloadsView.vue'

const store = reactive({
  downloads: [] as DownloadedTrack[],
  activeDownloads: [] as ActiveDownloadTask[],
  runningDownloadCount: 0,
  initEvents: async () => {},
  loadDownloads: async () => {},
  isDownloading: () => false,
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('vue-i18n', () => ({
  useI18n: () => ({
    t: (key: string, args?: { count?: number }) => (args?.count === undefined ? key : `${key}:${args.count}`),
    locale: { value: 'en' },
  }),
}))
vi.mock('@/stores/download', () => ({ useDownloadStore: () => store }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ currentTrack: null }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({}) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ downloadParallelism: 3 }) }))
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/mods/app/ModContextMenu.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/ui/CustomSelect.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/ui/M3Dialog.vue', () => ({ default: { render: () => null } }))

/** 记下正在观察的哨兵，由测试决定它何时滚进预加载范围 */
const watched = new Map<Element, () => void>()
class FakeObserver {
  private element: Element | null = null
  constructor(private callback: (entries: { isIntersecting: boolean }[]) => void) {}
  observe(element: Element) {
    this.element = element
    watched.set(element, () => this.callback([{ isIntersecting: true }]))
  }
  disconnect() {
    if (this.element) watched.delete(this.element)
  }
}

const task = (index: number, progress = 0): ActiveDownloadTask => ({
  trackId: `t${index}`, title: `task ${index}`, artist: '', status: 'downloading', progress,
}) as ActiveDownloadTask
const download = (index: number): DownloadedTrack => ({
  id: `d${index}`, title: `song ${index}`, artist: '', filePath: `/music/${index}.mp3`, fileSize: 1, downloadedAt: 10_000 - index,
}) as DownloadedTrack
const range = <T>(length: number, make: (index: number) => T) => Array.from({ length }, (_, index) => make(index))

const props = reactive({ embedded: true, searchQuery: '' })
let app: App | null = null
const rows = (name: 'task' | 'download') => document.querySelectorAll(`.${name}-row`).length
async function reachEndOf(list: 'active-section' | 'downloads-section') {
  watched.get(document.querySelector(`.${list} .list-sentinel`)!)!()
  await nextTick()
  await nextTick()
}

beforeEach(async () => {
  vi.stubGlobal('IntersectionObserver', FakeObserver)
  watched.clear()
  props.searchQuery = ''
  store.activeDownloads = range(250, index => task(index))
  store.downloads = range(1000, download)
  app = createApp({ render: () => h(DownloadsView, props) })
  app.mount(document.body.appendChild(document.createElement('div')))
  await nextTick()
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

describe('DownloadsView', () => {
  it('renders both lists in chunks and grows each one when its own end comes near', async () => {
    expect([rows('task'), rows('download')]).toEqual([100, 100])
    await reachEndOf('downloads-section')
    expect([rows('task'), rows('download')]).toEqual([100, 200])
    await reachEndOf('active-section')
    await reachEndOf('active-section')
    expect([rows('task'), rows('download')]).toEqual([250, 200])
    expect(document.querySelector('.active-section .list-sentinel')).toBeNull()
  })

  it('keeps the rows already shown when progress arrives or a finished song is added on top', async () => {
    await reachEndOf('active-section')
    await reachEndOf('downloads-section')
    // 第一个任务下完：任务列表的首项换人，新文件排到已下载的最前面
    store.activeDownloads = range(249, index => task(index + 1, 40))
    store.downloads = [{ ...download(5000), downloadedAt: 20_000 }, ...range(1000, download)]
    await nextTick()
    expect([rows('task'), rows('download')]).toEqual([200, 200])
    expect(document.querySelector('.download-row .track-title')?.textContent).toBe('song 5000')
  })

  it('starts over for a new search while the counts and select-all still cover the whole list', async () => {
    await reachEndOf('downloads-section')
    props.searchQuery = 'song'
    await nextTick()
    expect(rows('download')).toBe(100)

    const button = (text: string) => [...document.querySelectorAll<HTMLButtonElement>('.toolbar-actions button')]
      .find(element => element.textContent?.includes(text))!
    button('download.select').click()
    await nextTick()
    button('download.select_all').click()
    await nextTick()
    expect(button('download.delete_selected').textContent).toContain('download.delete_selected:1000')
  })

  it('explains why a music server refused a download instead of showing its code', async () => {
    store.activeDownloads = ['API error: subsonic:forbidden', 'HTTP 403']
      .map((message, index) => ({ ...task(index), status: 'error', message }))
    await nextTick()
    expect([...document.querySelectorAll('.task-subtitle')].map(cell => cell.textContent)).toEqual([
      '— · download.download_failed · server.error_forbidden', '— · download.download_failed · HTTP 403',
    ])
  })
})
