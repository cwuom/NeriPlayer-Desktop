import { roamingModesOf, type RoamingMode } from './roamingModes'

/** 一个台的两种色相，漫游卡片用它们铺底色：换台就换一种光 */
export type RoamingAura = readonly [number, number]

export const IDLE_AURA: RoamingAura = [268, 316]

const NAMED: Record<string, RoamingAura> = {
  DEFAULT: [274, 326], FAMILIAR: [48, 18], EXPLORE: [205, 158],
  EXERCISE: [32, 8], FOCUS: [236, 208], SLEEP_HELP: [282, 262], COMMUTE: [222, 252], TAKE_SHOWER: [200, 178],
  COFFEE_SHOP: [58, 34], RAINY: [232, 200], GAMES: [302, 268], DANCE: [344, 304],
  NIGHT_EMO: [276, 246], RELAX: [168, 204], CHEERFUL: [52, 12], LYRICAL: [330, 288], CURE: [150, 178],
  SWEET: [2, 336], INSPIRATIONAL: [38, 66],
}

/** 曲风和语种没有约定俗成的颜色，按顺序绕色环取，相邻的台颜色也分得开 */
const GOLDEN_ANGLE = 137.5
const SPREAD = 42

export function roamingAura(mode: RoamingMode | null): RoamingAura {
  if (!mode) return IDLE_AURA
  const named = NAMED[mode.id]
  if (named) return named
  const index = roamingModesOf(mode.group).findIndex(item => item.id === mode.id)
  const hue = Math.round((index * GOLDEN_ANGLE + 20) % 360)
  return [hue, (hue + SPREAD) % 360]
}
