// 模组对内置动态背景的调整，全部限制在不会闪烁、不会糊成一片的范围内
import type { ModBackground } from '../types'
import { clamp } from '../read'
import { parseModColor } from './colors'

const MAX_COLORS = 5
const MAX_FACTOR = 3
const MAX_OFFSET = 0.5

export interface BackgroundTuning {
  speed: number
  reactivity: number
  saturation: number
  brightness: number
  colors: readonly number[][]
}

export const PLAIN_TUNING: BackgroundTuning = Object.freeze({ speed: 1, reactivity: 1, saturation: 0, brightness: 0, colors: [] })

const factor = (value: number | null): number => clamp(value ?? 1, 0, MAX_FACTOR)
const offset = (value: number | null): number => clamp(value ?? 0, -MAX_OFFSET, MAX_OFFSET)

export function tuningOf(background: ModBackground | null | undefined): BackgroundTuning {
  if (!background) return PLAIN_TUNING
  return {
    speed: factor(background.speed),
    reactivity: factor(background.reactivity),
    saturation: offset(background.saturation),
    brightness: offset(background.brightness),
    colors: (background.colors ?? []).flatMap(text => {
      const color = parseModColor(text)
      return color ? [color] : []
    }).slice(0, MAX_COLORS),
  }
}

/** `points` 是内置背景每个色点的 RGBA；模组给的颜色不够时循环使用 */
export function tunedColors<T extends number[][]>(tuning: BackgroundTuning, points: T): T {
  const { colors } = tuning
  if (!colors.length) return points
  return points.map((point, index) => [...colors[index % colors.length].slice(0, 3), point[3]]) as T
}
