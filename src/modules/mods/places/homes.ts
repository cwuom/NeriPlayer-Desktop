// 首页现在归谁，和它想怎么排应用自己的那几部分。归谁和设置里显示的是同一个算法
import { homeTakeover } from '../manage/overview'
import type { InstalledMod, ModHomeSpec } from '../types'

/** 刚存了新版本的脚本还没来得及再说一遍要什么，等它这么久，首页才不会闪一下 */
export const RESTART_WAIT_MS = 1_000

export const homeOwner = (mods: readonly InstalledMod[]): InstalledMod | null => homeTakeover(mods).owner

const saysNothing = ({ contributions: { home, pages, buttons, tabs, cards, menu, source, events, hooks } }: InstalledMod): boolean =>
  !home && !source && [pages, buttons, tabs, cards, menu, events, hooks].every(list => !list.length)

/** 关掉、收回权限和它自己说不要了都不算 */
export const isRestarting = (mods: readonly InstalledMod[], modId: string): boolean => mods.some(mod =>
  mod.manifest.id === modId && mod.running && mod.allowed.includes('ui.home') && saysNothing(mod))

/** `visible` 是用户自己开着的。用户关掉的不会因为模组提到就又出现；全藏起来时不听它的，空着的首页看起来像坏了 */
export function arrangeHome(visible: readonly string[], { order, hidden }: Pick<ModHomeSpec, 'order' | 'hidden'>): string[] {
  const first = [...new Set(order)].filter(id => visible.includes(id))
  const ordered = [...first, ...visible.filter(id => !first.includes(id))]
  const left = ordered.filter(id => !hidden.includes(id))
  return left.length ? left : ordered
}

export const hidesAll = (visible: readonly string[], hidden: readonly string[]): boolean =>
  visible.length > 0 && visible.every(id => hidden.includes(id))
