import { computed, nextTick, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRoute } from 'vue-router'

export type SettingsSectionId =
  | 'accounts'
  | 'backup'
  | 'listen_together'
  | 'general'
  | 'home'
  | 'shortcuts'
  | 'mods'
  | 'appearance'
  | 'now_playing'
  | 'lyrics'
  | 'desktop_lyrics'
  | 'playback'
  | 'quality'
  | 'audio'
  | 'audio_effects'
  | 'downloads'
  | 'storage'
  | 'network'
  | 'performance'
  | 'about'

const SETTINGS_UI_STATE_KEY = 'neri:settings-ui-state'
/** 路由 `focus` 参数对应的设置项标题文案键：兼容渲染提示里的「打开设置」直接定位到那一项 */
const ROUTE_FOCUS_TITLES: Record<string, string> = {
  'graphics-mode': 'settings.graphics_compat_mode',
  'music-servers': 'server.add',
}
export const SETTINGS_SECTION_IDS: SettingsSectionId[] = [
  'accounts', 'backup', 'listen_together', 'general', 'home', 'shortcuts', 'mods',
  'appearance', 'now_playing', 'lyrics', 'desktop_lyrics', 'playback', 'quality', 'audio', 'audio_effects',
  'downloads', 'storage', 'network', 'performance', 'about',
]
/** 并进别处的旧分区：升级前记住的位置、旧链接仍能打开对应的新分区 */
const MERGED_SECTIONS = new Map<string, SettingsSectionId>([
  ['language', 'general'],
  ['background', 'appearance'],
  ['playback_sources', 'quality'],
  ['motion', 'performance'],
])

export function resolveSettingsSection(id: unknown): SettingsSectionId | null {
  const name = String(id ?? '')
  return MERGED_SECTIONS.get(name) ?? SETTINGS_SECTION_IDS.find(section => section === name) ?? null
}

export type SettingsUiState = {
  activeSection?: SettingsSectionId
  expandedSections?: string[]
  scrollPositions?: Record<string, number>
}

export interface SettingsNavItem {
  id: SettingsSectionId
  label: string
  description: string
  icon: string
}

export interface SettingsNavGroup {
  label?: string
  items: SettingsNavItem[]
}

// 存储读取失败或内容损坏时一律回到默认分区，读取本身也放在 try 里兜底
export function readSettingsUiState(storage?: Pick<Storage, 'getItem'>): SettingsUiState {
  try {
    const parsed = JSON.parse((storage ?? localStorage).getItem(SETTINGS_UI_STATE_KEY) || '{}') as SettingsUiState
    const activeSection = resolveSettingsSection(parsed?.activeSection)
    return activeSection ? { ...parsed, activeSection } : {}
  } catch {
    return {}
  }
}

export function useSettingsSections() {
  const { t } = useI18n()

  const savedSettingsUiState = readSettingsUiState()
  const expandedSections = ref<Set<string>>(new Set(savedSettingsUiState.expandedSections))
  const activeSettingsSection = ref<SettingsSectionId>(savedSettingsUiState.activeSection || 'general')
  const sectionScrollPositions = ref<Record<string, number>>(savedSettingsUiState.scrollPositions || {})
  const settingsContentRef = ref<HTMLElement | null>(null)

  function settingsScrollContainer() {
    const settingsContent = settingsContentRef.value
    if (!settingsContent) return null
    if (settingsContent.scrollHeight > settingsContent.clientHeight + 1) return settingsContent
    return settingsContent.closest('.content') as HTMLElement | null
  }

  function persistSettingsUiState() {
    try {
      localStorage.setItem(SETTINGS_UI_STATE_KEY, JSON.stringify({
        activeSection: activeSettingsSection.value,
        expandedSections: Array.from(expandedSections.value),
        scrollPositions: sectionScrollPositions.value,
      }))
    } catch {
      // UI 状态保存失败不影响设置项
    }
  }

  function rememberSettingsScrollPosition() {
    const container = settingsScrollContainer()
    if (!container) return
    sectionScrollPositions.value = {
      ...sectionScrollPositions.value,
      [activeSettingsSection.value]: container.scrollTop,
    }
  }

  async function restoreSettingsScrollPosition(section: SettingsSectionId) {
    await nextTick()
    const container = settingsScrollContainer()
    if (!container) return
    container.scrollTo({
      top: Math.max(0, sectionScrollPositions.value[section] || 0),
      behavior: 'auto',
    })
  }

  const settingsNavGroups = computed<SettingsNavGroup[]>(() => [
    {
      label: t('settings.nav_group_sync'),
      items: [
        { id: 'accounts', label: t('settings.accounts'), description: t('settings.nav_accounts_desc'), icon: 'account_circle' },
        { id: 'backup', label: t('settings.backup'), description: t('settings.nav_backup_desc'), icon: 'sync' },
        { id: 'listen_together', label: t('listen_together.title'), description: t('settings.nav_listen_together_desc'), icon: 'group' },
      ],
    },
    {
      label: t('settings.nav_group_general'),
      items: [
        { id: 'general', label: t('settings.general'), description: t('settings.nav_general_desc'), icon: 'settings' },
        { id: 'home', label: t('settings.home_section'), description: t('settings.nav_home_desc'), icon: 'home' },
        { id: 'shortcuts', label: t('shortcuts.title'), description: t('settings.nav_shortcuts_desc'), icon: 'keyboard' },
        { id: 'mods', label: t('mods.page_title'), description: t('mods.page_desc'), icon: 'extension' },
      ],
    },
    {
      label: t('settings.nav_group_look'),
      items: [
        { id: 'appearance', label: t('settings.appearance'), description: t('settings.nav_appearance_desc'), icon: 'palette' },
        { id: 'now_playing', label: t('settings.now_playing_section'), description: t('settings.nav_now_playing_desc'), icon: 'album' },
        { id: 'lyrics', label: t('settings.lyrics'), description: t('settings.nav_lyrics_desc'), icon: 'lyrics' },
        { id: 'desktop_lyrics', label: t('desktop_lyrics.title'), description: t('settings.nav_desktop_lyrics_desc'), icon: 'subtitles' },
      ],
    },
    {
      label: t('settings.nav_group_sound'),
      items: [
        { id: 'playback', label: t('settings.playback_section'), description: t('settings.nav_playback_desc'), icon: 'play_circle' },
        { id: 'quality', label: t('settings.quality_section'), description: t('settings.nav_quality_desc'), icon: 'high_quality' },
        { id: 'audio', label: t('settings.audio_section'), description: t('settings.nav_audio_desc'), icon: 'speaker' },
        { id: 'audio_effects', label: t('settings.audio_effects_section'), description: t('settings.audio_effects_desc'), icon: 'tune' },
      ],
    },
    {
      label: t('settings.nav_group_data'),
      items: [
        { id: 'downloads', label: t('settings.downloads_section'), description: t('settings.nav_downloads_desc'), icon: 'download' },
        { id: 'storage', label: t('settings.storage'), description: t('settings.nav_storage_desc'), icon: 'storage' },
        { id: 'network', label: t('settings.network'), description: t('settings.nav_network_desc'), icon: 'router' },
      ],
    },
    {
      label: t('settings.nav_group_system'),
      items: [
        { id: 'performance', label: t('settings.performance_section'), description: t('settings.nav_performance_desc'), icon: 'speed' },
        { id: 'about', label: t('settings.about'), description: t('settings.about_desc'), icon: 'info' },
      ],
    },
  ])

  const activeSettingsItem = computed(() => settingsNavGroups.value
    .flatMap(group => group.items)
    .find(item => item.id === activeSettingsSection.value))

  function selectSettingsSection(id: SettingsSectionId) {
    if (id === activeSettingsSection.value) return
    // 换分区一律从头看起；滚动位置只为离开设置页后再回到同一分区而保留
    sectionScrollPositions.value = {}
    activeSettingsSection.value = id
    persistSettingsUiState()
    // 归零由面板过渡的 onPanelEnter 钩子触发（等新面板插入布局后再滚动）
  }

  function toggleSection(key: string) {
    const next = new Set(expandedSections.value)
    if (next.has(key)) next.delete(key)
    else next.add(key)
    expandedSections.value = next
    persistSettingsUiState()
  }
  function isExpanded(key: string) { return expandedSections.value.has(key) }

  // 其它地方（桌面歌词工具栏、播放页的「设置」）用 ?section=…&focus=… 直接打开某个分区
  const route = useRoute()
  // 要定位到具体设置项时交给设置搜索的定位逻辑：它会等分区切换的过渡结束再滚动，不会被恢复滚动位置覆盖
  const requestedSettingsItem = ref<{ section: SettingsSectionId; titleKey: string } | null>(null)
  function applyRouteSection() {
    const section = resolveSettingsSection(route.query.section)
    if (!section) return
    const focus = String(route.query.focus || '')
    const titleKey = ROUTE_FOCUS_TITLES[focus]
    if (titleKey) {
      requestedSettingsItem.value = { section, titleKey }
      return
    }
    // 带 focus 打开的分区从头看起，不回到上次滚到的位置
    if (focus) {
      if (section === activeSettingsSection.value) settingsScrollContainer()?.scrollTo({ top: 0, behavior: 'smooth' })
      sectionScrollPositions.value = { ...sectionScrollPositions.value, [section]: 0 }
    }
    selectSettingsSection(section)
  }

  // `mod` 要打开哪个模组的详情，由模组那一页自己读
  watch(() => [route.query.section, route.query.focus, route.query.mod], applyRouteSection)

  return {
    expandedSections,
    activeSettingsSection,
    settingsContentRef,
    settingsNavGroups,
    activeSettingsItem,
    persistSettingsUiState,
    rememberSettingsScrollPosition,
    restoreSettingsScrollPosition,
    selectSettingsSection,
    toggleSection,
    isExpanded,
    applyRouteSection,
    requestedSettingsItem,
  }
}

export type SettingsSections = ReturnType<typeof useSettingsSections>
