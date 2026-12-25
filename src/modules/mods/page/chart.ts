// 图表的数据怎么变成路径。画布的单位就是像素，大小变了重新算一次
import { clamp } from '../read'
import { colorCss } from './css'
import type { BarsBlock, ChartBlock, PageBar } from './model'
import type { PageColor } from './styles'

export interface ChartRange { low: number, high: number }
export interface ChartPoint { x: number, y: number }

/** 纵轴的范围。数据全一样时也要留出高度，不然画成一条贴边的线 */
export function chartRange(block: ChartBlock): ChartRange {
  const values = block.series.flatMap(line => line.values)
  const low = block.min ?? values.reduce((least, value) => Math.min(least, value), 0)
  const high = block.max ?? values.reduce((most, value) => Math.max(most, value), values.length ? -Infinity : 1)
  return { low, high: high > low ? high : low + 1 }
}

/** 只有一个点时在正中间 */
export const pointX = (index: number, count: number, width: number): number =>
  (count === 1 ? width / 2 : width * index / (count - 1))

export const chartPoints = (values: readonly number[], range: ChartRange, width: number, height: number): ChartPoint[] =>
  values.map((value, index) => ({
    x: pointX(index, values.length, width),
    y: height * (1 - clamp((value - range.low) / (range.high - range.low), 0, 1)),
  }))

const at = ({ x, y }: ChartPoint): string => `${Math.round(x * 10) / 10} ${Math.round(y * 10) / 10}`

/** 在两个点中间水平地转弯，曲线不会冲过数据的最高和最低 */
export function linePath(points: readonly ChartPoint[]): string {
  if (!points.length) return ''
  const turns = points.slice(1).map((to, index) => {
    const from = points[index]
    const middle = (from.x + to.x) / 2
    return `C${at({ x: middle, y: from.y })} ${at({ x: middle, y: to.y })} ${at(to)}`
  })
  return `M${at(points[0])}${turns.join('')}`
}

export function areaPath(points: readonly ChartPoint[], height: number): string {
  if (!points.length) return ''
  return `${linePath(points)}L${at({ x: points[points.length - 1].x, y: height })}L${at({ x: points[0].x, y: height })}Z`
}

/** 每隔几个写一个才不会叠在一起。`each` 是一个字连同空隙要占的宽度 */
export const labelStep = (count: number, each: number, width: number): number =>
  (count < 2 ? 1 : Math.max(1, Math.ceil(each * (count - 1) / Math.max(1, width))))

/** 最后一个一定写出来 */
export const shownLabels = (labels: readonly string[], step: number): { text: string, index: number }[] =>
  labels.map((text, index) => ({ text, index })).filter(({ index }) => (labels.length - 1 - index) % step === 0)

/** 整数不带小数点 */
export const chartNumber = (value: number): string =>
  (Number.isInteger(value) && Math.abs(value) < 1e9 ? String(value) : value.toFixed(1))

const DEFAULT_INKS: PageColor[] = [
  { role: 'primary', rgb: null, alpha: 1 }, { role: 'tertiary', rgb: null, alpha: 1 },
  { role: 'secondary', rgb: null, alpha: 1 }, { role: 'primary', rgb: null, alpha: 0.45 },
]

/** 没写颜色时依次用主题里的几种，不同的线看得出是哪一条 */
export function chartInk(color: PageColor | null, index: number): string {
  const ink = color ?? DEFAULT_INKS[index % DEFAULT_INKS.length]
  return colorCss(color || index < DEFAULT_INKS.length ? ink : { ...ink, alpha: ink.alpha * 0.6 })
}

export interface DonutArc { from: number, length: number }
const GAP = 2.5 / 360

/** 每块从哪里开始、占多长，整圈是 1。每块之间留一条细缝，只有一块时不用留 */
export function donutArcs(block: ChartBlock): DonutArc[] {
  const whole = block.slices.reduce((sum, slice) => sum + slice.value, 0)
  let from = 0
  return block.slices.map(slice => {
    const share = whole > 0 ? slice.value / whole : 0
    const gap = share >= 0.02 && share <= 0.98 ? GAP : 0
    const arc = { from: from + gap / 2, length: Math.max(0, share - gap) }
    from += share
    return arc
  })
}

/** 给读屏念的一句话 */
export function chartWords(block: ChartBlock): string {
  if (block.kind === 'donut') return block.slices.map(slice => `${slice.title} ${slice.label || chartNumber(slice.value) + block.unit}`).join(', ')
  return block.series.filter(line => line.values.length).map(line => {
    const range = [Math.min(...line.values), Math.max(...line.values)].map(chartNumber).join('–')
    return `${line.title} ${range}${block.unit}`.trim()
  }).join(', ')
}

/** 一条占满格的多少 */
export function barFraction(block: BarsBlock, bar: PageBar): number {
  const full = block.max > 0 ? block.max : block.items.reduce((most, one) => Math.max(most, one.value), 0)
  return full > 0 ? clamp(bar.value / full, 0, 1) : 0
}

export const statColumns = (width: number, count: number): number => {
  if (width >= 600) return clamp(count, 1, 4)
  return count === 3 ? 3 : clamp(count, 1, 2)
}
