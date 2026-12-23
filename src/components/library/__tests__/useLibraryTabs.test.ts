import { effectScope, nextTick, reactive, type EffectScope } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { LibraryTabKey } from '@/modules/library/libraryTabOrder'

const route = reactive<{ query: Record<string, unknown> }>({ query: {} })
const settings = reactive<{ libraryTabOrder: LibraryTabKey[] }>({ libraryTabOrder: [] })

vi.mock('vue-router', () => ({ useRoute: () => route }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => settings }))

const { useLibraryTabs: createLibraryTabs } = await import('../useLibraryTabs')

let scope: EffectScope | null = null
function useLibraryTabs() {
  scope = effectScope()
  return scope.run(createLibraryTabs)!
}

beforeEach(() => {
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
})
