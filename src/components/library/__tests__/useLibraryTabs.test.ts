import { createPinia, setActivePinia } from 'pinia'
import { effectScope, nextTick, reactive, type EffectScope } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { LibraryTabKey } from '@/modules/library/libraryTabOrder'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import type { ModSourceSpec } from '@/modules/mods/types'

const route = reactive<{ query: Record<string, unknown> }>({ query: {} })
const settings = reactive<{ libraryTabOrder: LibraryTabKey[] }>({ libraryTabOrder: [] })

vi.mock('vue-router', () => ({ useRoute: () => route }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => settings }))

const { useLibraryTabs: createLibraryTabs } = await import('../useLibraryTabs')
const { useModsStore } = await import('@/stores/mods')

let scope: EffectScope | null = null
function useLibraryTabs() {
  scope = effectScope()
  return scope.run(createLibraryTabs)!
}

beforeEach(() => {
  setActivePinia(createPinia())
  route.query = {}
  settings.libraryTabOrder = []
})

afterEach(() => {
  scope?.stop()
  scope = null
})

describe('useLibraryTabs', () => {
  it('lists tabs in the saved order', () => {
    settings.libraryTabOrder = ['youtube_music', 'favorite']
    const { tabs } = useLibraryTabs()
    expect(tabs.value.map(tab => tab.key)).toEqual([
      'youtube_music', 'favorite', 'local', 'my_music', 'downloads', 'netease', 'bilibili',
    ])
    expect(tabs.value[1]).toMatchObject({ label: 'library.tab_favorites', icon: 'favorite' })
  })

  it('opens on the first ordered tab and follows it until the user picks one', () => {
    const { activeTab } = useLibraryTabs()
    expect(activeTab.value).toBe('local')
    // 设置读入或在设置页改了顺序：还没选过就换到新的第一个
    settings.libraryTabOrder = ['favorite']
    expect(activeTab.value).toBe('favorite')

    activeTab.value = 'downloads'
    settings.libraryTabOrder = ['netease']
    expect(activeTab.value).toBe('downloads')
  })

  it('honours the route tab, including the legacy NetEase sub tab aliases', async () => {
    settings.libraryTabOrder = ['favorite']
    route.query = { tab: 'netease_albums' }
    const { activeTab, neteaseCategory } = useLibraryTabs()
    expect(activeTab.value).toBe('netease')
    expect(neteaseCategory.value).toBe('albums')

    route.query = { tab: 'bilibili_favorites' }
    await nextTick()
    expect(activeTab.value).toBe('bilibili')

    route.query = { tab: 'netease_playlists' }
    await nextTick()
    expect(activeTab.value).toBe('netease')
    expect(neteaseCategory.value).toBe('playlists')

    route.query = { tab: 'unknown' }
    await nextTick()
    expect(activeTab.value).toBe('netease')
  })

  it('keeps a separate search query per tab', () => {
    const { activeTab, tabQuery } = useLibraryTabs()
    tabQuery.value = 'jay'
    activeTab.value = 'favorite'
    expect(tabQuery.value).toBe('')
    tabQuery.value = 'mix'
    activeTab.value = 'local'
    expect(tabQuery.value).toBe('jay')
  })

  it('puts the tabs of mods last and leaves one whose mod is gone', async () => {
    vi.useFakeTimers()
    const mods = useModsStore()
    route.query = { tab: 'mod:com.example.a' }
    const { tabs, activeTab, modTab } = useLibraryTabs()
    expect([activeTab.value, modTab.value]).toEqual(['local', null])

    const source: ModSourceSpec = { name: '示例', icon: null, qualities: [], methods: ['playlists'], levels: [], kinds: [], tags: [], linkHosts: [], login: null }
    mods.mods = [modOf({ id: 'com.example.a', allowed: ['source'], contributions: { source } })]
    mods.ready = true
    await nextTick()
    expect(tabs.value.at(-1)).toMatchObject({ key: 'mod:com.example.a', label: '示例' })
    expect([activeTab.value, modTab.value?.title]).toEqual(['mod:com.example.a', '示例'])

    // 重新启动只离开一会儿，用户还看着它
    const running = mods.mods
    mods.mods = []
    await nextTick()
    vi.advanceTimersByTime(1_000)
    mods.mods = running
    await nextTick()
    vi.advanceTimersByTime(5_000)
    expect(activeTab.value).toBe('mod:com.example.a')

    mods.mods = []
    await nextTick()
    vi.advanceTimersByTime(2_000)
    expect(activeTab.value).toBe('local')
    vi.useRealTimers()
  })
})
