// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import { createMemoryHistory, createRouter } from 'vue-router'
import { useSettingsSearch } from '@/components/settings/useSettingsSearch'
import { useSettingsSections, type SettingsSectionId } from '@/components/settings/useSettingsSections'

// 滚动与模组页无关，不加载整个模组管理 store
vi.mock('@/stores/mods/manage', () => ({ useModManageStore: () => ({ openedId: null }) }))

const STATE_KEY = 'neri:settings-ui-state'

let app: App | null = null
beforeEach(() => {
  const saved = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => { saved.set(key, value) },
  })
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

function saveState(state: object) {
  localStorage.setItem(STATE_KEY, JSON.stringify(state))
}

// 与设置页相同的接线：面板区是滚动容器，新面板进场时调用 onPanelEnter
async function openSettings() {
  app?.unmount()
  let sections!: ReturnType<typeof useSettingsSections>
  let search!: ReturnType<typeof useSettingsSearch>
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: '/', component: { render: () => null } }] })
  app = createApp({
    setup() {
      sections = useSettingsSections()
      search = useSettingsSearch(sections)
      return () => h('div', { ref: sections.settingsContentRef })
    },
  })
  app.use(router)
  app.use(createI18n({ legacy: false, locale: 'en', missingWarn: false, fallbackWarn: false, messages: { en: {} } }))
  const root = document.createElement('div')
  document.body.append(root)
  app.mount(root)
  const content = sections.settingsContentRef.value
  if (!content) throw new Error('settings content missing')
  Object.defineProperty(content, 'scrollHeight', { value: 2000 })
  Object.defineProperty(content, 'clientHeight', { value: 500 })
  await sections.restoreSettingsScrollPosition(sections.activeSettingsSection.value)

  async function select(id: SettingsSectionId) {
    const changed = id !== sections.activeSettingsSection.value
    sections.selectSettingsSection(id)
    // 分区没变时面板的 key 不变，不会有进场过渡
    if (changed) search.onPanelEnter()
    await nextTick()
    await nextTick()
  }
  function leave() {
    sections.rememberSettingsScrollPosition()
    sections.persistSettingsUiState()
  }
  return { content, select, leave }
}

describe('settings section scroll', () => {
  it('opens a section at the top even if it was scrolled last time', async () => {
    const { content, select } = await openSettings()
    await select('about')
    content.scrollTop = 300
    await select('backup')
    expect(content.scrollTop).toBe(0)
    content.scrollTop = 200
    await select('about')
    expect(content.scrollTop).toBe(0)
  })

  it('ignores positions that earlier versions saved for other sections', async () => {
    saveState({ activeSection: 'backup', scrollPositions: { backup: 200, about: 300 } })
    const { content, select } = await openSettings()
    expect(content.scrollTop).toBe(200)
    await select('about')
    expect(content.scrollTop).toBe(0)
  })

  it('keeps the position when the open section is selected again', async () => {
    const { content, select } = await openSettings()
    await select('about')
    content.scrollTop = 300
    await select('about')
    expect(content.scrollTop).toBe(300)
  })

  it('returns to the same place after leaving settings and coming back', async () => {
    const first = await openSettings()
    await first.select('about')
    first.content.scrollTop = 300
    first.leave()
    const second = await openSettings()
    expect(second.content.scrollTop).toBe(300)
  })
})
