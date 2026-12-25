// 模组放在应用自己页面里的东西：顶栏按钮、卡片、标签和首页
import { computed, shallowRef, watch } from 'vue'
import { defineStore } from 'pinia'
import i18n from '@/i18n'
import { chooseModHome, reportToMod, tapMod } from '@/modules/mods/api'
import type { ModOperations } from '@/modules/mods/host'
import type { ModIcon, ModPageTarget } from '@/modules/mods/types'
import { homeGroupOrder, isHomeSectionVisible } from '@/modules/home/homeLayout'
import {
  buttonInput, placedButtons, placedCards, placedTabs, targetAbout, type PlacedButton, type PlacedCard, type PlaceSubject,
} from '@/modules/mods/places/bars'
import { arrangeHome, hidesAll, homeOwner, isRestarting, RESTART_WAIT_MS } from '@/modules/mods/places/homes'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { useModsStore } from './index'
import { openModTarget } from './screen/navigation'
import { tellPressFailure } from './screen/pages'

/** 探索页、媒体库里直接显示一个模组页面的标签 */
export interface ModTab {
  /** `mod:<模组编号>:<标签编号>`，可以存进设置 */
  key: string
  modId: string
  title: string
  icon: ModIcon | null
  page: ModPageTarget
  /** 替换掉这个模组音源自己的标签 */
  source: boolean
}

export const useModPlacesStore = defineStore('modPlaces', () => {
  const mods = useModsStore()
  const homeId = shallowRef<string | null>(null)
  let holding: ReturnType<typeof setTimeout> | undefined

  const tabs = (place: 'library' | 'explore'): ModTab[] =>
    placedTabs(mods.mods, place).map(({ id, ...tab }) => ({ key: `mod:${tab.modId}:${id}`, ...tab }))
  const buttons = (place: string): PlacedButton[] => placedButtons(mods.mods, place)
  const cards = (place: string): PlacedCard[] => placedCards(mods.mods, place)

  function press({ modId, id, page }: PlacedButton, subject: PlaceSubject | null): void {
    if (page) return openModTarget(modId, targetAbout(page, subject))
    tapMod(modId, `bar.${id}`, buttonInput(subject)).catch(error => tellPressFailure(modId, error))
  }

  // 只有重新开始的模组等它一小会儿，别的变化都是当场的，首页不能停在关掉的模组上
  watch(() => mods.mods, (installed) => {
    clearTimeout(holding)
    const settle = () => { homeId.value = homeOwner(mods.mods)?.manifest.id ?? null }
    if (homeId.value && isRestarting(installed, homeId.value)) holding = setTimeout(settle, RESTART_WAIT_MS)
    else settle()
  }, { immediate: true })

  const homeMod = computed(() => (homeId.value ? mods.find(homeId.value) : null))
  /** 整个换掉首页的那一页 */
  const homePage = computed<ModPageTarget | null>(() => homeMod.value?.contributions.home?.page ?? null)

  let scolded = ''
  /** 应用自己的首页上，几个大栏目按模组说的排 */
  function arrange(visible: string[]): string[] {
    const mod = homeMod.value
    const spec = mod?.contributions.home
    if (!mod || !spec || spec.page) return visible
    if (hidesAll(visible, spec.hidden) && scolded !== mod.sha256) {
      scolded = mod.sha256
      reportToMod(mod.manifest.id, 'w', 'neri.ui.home would hide every section of Home, so nothing is hidden').catch(() => {})
    }
    return arrangeHome(visible, spec)
  }

  /** 换回应用自己的首页，可以马上反悔 */
  async function takeHomeBack(): Promise<void> {
    const mod = homeMod.value
    if (!mod) return
    const t = i18n.global.t
    const choose = (modId: string | null) => chooseModHome(modId).catch(error => tellPressFailure(mod.manifest.id, error))
    await choose(null)
    useToastStore().show(t('mods.home_returned', [t('mods.home_title')]), 'info', {
      duration: 6_000, action: { label: t('mods.editor_undo'), handler: () => choose(mod.manifest.id) },
    })
  }

  return { tabs, buttons, cards, press, homeMod, homePage, arrange, takeHomeBack }
})

const SECTION_NAMES: Record<string, string> = { continue: 'home.continue_play' }

export const placeOperations: ModOperations = {
  'ui.homeSections': () => {
    const { homeLayout, internationalizationEnabled } = useSettingsStore()
    return homeGroupOrder(homeLayout, internationalizationEnabled ? 'international' : 'domestic').map(id => ({
      id, title: i18n.global.t(SECTION_NAMES[id] ?? `home.layout.names.${id}`), visible: isHomeSectionVisible(homeLayout, id),
    }))
  },
}
