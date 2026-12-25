// 模组改的外观：背景、动效、主题色、图标、文字和换歌动画。没有开着的模组时一样都不做
import { computed, effectScope, ref, shallowRef, watch, type Ref } from 'vue'
import { defineStore } from 'pinia'
import i18n, { overrideTexts } from '@/i18n'
import { reportToMod } from '@/modules/mods/api'
import { appearanceOf, hasSchedule, type ModAppearance, type OwnedEffect, PLAIN_LOOK } from '@/modules/mods/look/appearance'
import { parseModColor } from '@/modules/mods/look/colors'
import { localDay, msToNextDay } from '@/modules/mods/look/dates'
import { EffectLedger } from '@/modules/mods/look/ledger'
import { overridesFor } from '@/modules/mods/look/texts'
import { tuningOf } from '@/modules/mods/look/tuning'
import type { InstalledMod, ModTheme } from '@/modules/mods/types'
import { useModsStore } from '@/stores/mods'
import { useToastStore } from '@/stores/toast'
import { createLogger } from '@/utils/logger'
import { setThemeOverride, type ThemeOverride } from '@/utils/themeColor'

const log = createLogger('mods')

/** 换了一份或者重新打开过，停掉的效果就再给一次机会 */
const stampOf = (mod: InstalledMod): string => `${mod.sha256}/${mod.activatedAt}`

function overrideOf(theme: ModTheme | null): ThemeOverride | null {
  const color = theme && parseModColor(`#${theme.color.replace('#', '')}`)
  if (!color) return null
  return { seed: [color[0] * 255, color[1] * 255, color[2] * 255], followCover: theme.followCover }
}

export const useModLookStore = defineStore('mod-look', () => {
  const mods = useModsStore()
  const today = ref(localDay(new Date()))
  const stopped = shallowRef<ReadonlySet<string>>(new Set())
  const told = new Set<string>()
  let ledger: EffectLedger | null = null

  // 模组列表每次都是重新读来的。内容没变就继续用原来的，正在画的效果不会重新来过
  const appearance = computed<ModAppearance>(before => {
    const now = mods.running.length ? appearanceOf(mods.mods, stopped.value, today.value) : PLAIN_LOOK
    return before && JSON.stringify(before) === JSON.stringify(now) ? before : now
  })
  const tuning = computed(() => tuningOf(appearance.value.background?.background))

  function tell(modId: string, level: 'i' | 'e', message: string): void {
    reportToMod(modId, level, message).catch(error => log.warn('a mod could not be told:', error))
  }

  /** 每次打开应用只说一遍 */
  function mention(modId: string, message: string): void {
    const key = `${modId}/${message}`
    if (told.has(key)) return
    told.add(key)
    tell(modId, 'i', message)
  }

  function openLedger(): EffectLedger {
    const opened = new EffectLedger(localStorage, value => { stopped.value = value })
    for (const key of opened.interrupted) {
      const [modId, id] = key.split('/')
      tell(modId, 'e', `effect ${id} stopped: the app closed while it was on trial`)
    }
    return opened
  }

  /** 要赶在画第一帧之前，所以列表一变就看 */
  function know(list: readonly InstalledMod[]): void {
    if (!ledger && !list.length) return
    ledger ??= openLedger()
    ledger.know(Object.fromEntries(list.map(mod => [mod.manifest.id, stampOf(mod)])))
  }

  const beginTrial = (effect: OwnedEffect): boolean => ledger?.begin(effect.key) ?? false
  const passTrial = (effect: OwnedEffect): void => ledger?.pass(effect.key)
  const endTrial = (effect: OwnedEffect): void => ledger?.end(effect.key)
  const isOnTrial = (effect: OwnedEffect): boolean => ledger?.isOnTrial(effect.key) ?? false
  const settleTrials = (): void => ledger?.settle()

  function stopEffect(effect: OwnedEffect, reason: string): void {
    ledger?.stop(effect.key)
    tell(effect.modId, 'e', `effect ${effect.id} stopped: ${reason}`)
  }

  function stopSlowEffect(effect: OwnedEffect): void {
    stopEffect(effect, 'it kept dropping frames')
    useToastStore().show(i18n.global.t('mods.look_effect_too_slow', [effect.modName]))
  }

  function refreshToday(): void {
    today.value = localDay(new Date())
  }

  return {
    today, appearance, tuning, know, mention, beginTrial, passTrial, endTrial, isOnTrial, settleTrials,
    stopEffect, stopSlowEffect, refreshToday,
  }
})

/** 过了零点换成新的一天。电脑睡着时定时器不走，所以回到窗口时再看一次 */
function followDays(refresh: () => void): () => void {
  let timer = 0
  const check = (): void => {
    window.clearTimeout(timer)
    timer = window.setTimeout(check, msToNextDay(new Date()))
    refresh()
  }
  check()
  window.addEventListener('focus', check)
  document.addEventListener('visibilitychange', check)
  return () => {
    window.clearTimeout(timer)
    window.removeEventListener('focus', check)
    document.removeEventListener('visibilitychange', check)
  }
}

/** 主窗口打开时调用一次，返回的函数用来收走 */
export function installModLook(): () => void {
  const mods = useModsStore()
  const look = useModLookStore()
  const locale = i18n.global.locale as unknown as Ref<string>
  const scope = effectScope(true)
  let turn = 0

  async function showTexts(): Promise<void> {
    const mine = ++turn
    const { texts } = look.appearance
    if (!Object.keys(texts).length) {
      overrideTexts(locale.value, {})
      return
    }
    // 名字对照表不小，有模组要换文字时才载入
    const { default: names } = await import('@/modules/mods/look/textNames.json')
    if (mine === turn) overrideTexts(locale.value, overridesFor(texts, locale.value, names))
  }

  scope.run(() => {
    watch(() => mods.mods, look.know, { immediate: true, flush: 'sync' })
    watch(() => look.appearance.theme, theme => setThemeOverride(overrideOf(theme)), { immediate: true })
    watch([() => look.appearance.texts, locale], () => {
      showTexts().catch(error => log.warn('texts of mods could not be shown:', error))
    }, { immediate: true })
    watch(() => hasSchedule(mods.mods), (has, _, onCleanup) => {
      if (has) onCleanup(followDays(look.refreshToday))
    }, { immediate: true })
  })
  window.addEventListener('pagehide', look.settleTrials)
  return () => {
    scope.stop()
    turn++
    window.removeEventListener('pagehide', look.settleTrials)
    setThemeOverride(null)
    overrideTexts(locale.value, {})
  }
}
