// 情绪光谱（对齐 Android MoodSpectrum）：宽度是收听占比，每种情绪按自己的轮廓隆起，交界处收窄并晕开。
// 高度与颜色都取在固定的横向网格上，占比变化时逐点过渡即可
import { moodColor, moodLift, smoothStep, type MusicMood } from './musicMood'

/** mood 为 null 表示归并的其余情绪 */
export interface SpectrumBand {
  mood: MusicMood | null
  start: number
  end: number
}

const REST = 0.3
/** 达到这个宽度才隆到全高，很窄的一段否则会变成一根尖刺 */
const FULL_WIDTH = 0.12
/** 相邻两段各拿出这么宽的比例用来过渡颜色 */
const BLEND = 0.16

/** 按占比铺满 0..1；只列出前 limit 种，其余并成一段 */
export function spectrumBands(
  moods: ReadonlyArray<{ mood: MusicMood, share: number }>,
  limit: number,
): SpectrumBand[] {
  const total = moods.reduce((sum, entry) => sum + entry.share, 0)
  if (total <= 0) return []
  let cursor = 0
  const bands: SpectrumBand[] = moods.slice(0, limit).map(entry => {
    const start = cursor
    cursor = Math.min(1, cursor + entry.share / total)
    return { mood: entry.mood, start, end: cursor }
  })
  if (moods.length > limit && cursor < 1) bands.push({ mood: null, start: cursor, end: 1 })
  else bands[bands.length - 1].end = 1
  return bands
}

export function bandAt(bands: readonly SpectrumBand[], fraction: number): SpectrumBand | undefined {
  return bands.find(band => fraction <= band.end) ?? bands[bands.length - 1]
}

export function spectrumHeightAt(bands: readonly SpectrumBand[], fraction: number): number {
  const band = bandAt(bands, fraction)
  const width = band ? band.end - band.start : 0
  if (!band || width <= 0) return REST
  return REST + (1 - REST) * moodLift(band.mood, (fraction - band.start) / width) * smoothStep(width / FULL_WIDTH)
}

/** 光谱在 fraction 处的 CSS 颜色；选中一种情绪时其余变淡。混色取自感知均匀的空间，避免中途发灰 */
export function spectrumColorAt(
  bands: readonly SpectrumBand[],
  fraction: number,
  selected: MusicMood | null,
): string {
  const color = (band: SpectrumBand) => {
    const base = moodColor(band.mood)
    return selected && band.mood !== selected ? `color-mix(in oklab, ${base} 32%, transparent)` : base
  }
  const index = bands.findIndex(band => fraction <= band.end)
  const band = bands[index]
  if (!band) return 'transparent'
  const blendOf = (target: SpectrumBand) => (target.end - target.start) * BLEND
  const mix = (left: SpectrumBand, right: SpectrumBand) => {
    const from = left.end - blendOf(left)
    const position = (fraction - from) / (blendOf(left) + blendOf(right))
    return `color-mix(in oklab, ${color(right)} ${Math.round(position * 100)}%, ${color(left)})`
  }
  const next = bands[index + 1]
  if (next && fraction > band.end - blendOf(band)) return mix(band, next)
  const previous = bands[index - 1]
  if (previous && fraction < band.start + blendOf(band)) return mix(previous, band)
  return color(band)
}

/** 由网格上的高度（0..1）围成上下对称的轮廓，两端收成圆头 */
export function spectrumPath(heights: readonly number[], width: number, height: number): string {
  if (heights.length < 2) return ''
  const center = height / 2
  const cap = height * REST / 2
  const points = heights.map((value, index) => {
    const x = width * index / (heights.length - 1)
    const drop = Math.max(0, cap - Math.min(x, width - x))
    return [x, value * center * Math.sqrt(Math.max(0, 1 - (drop / cap) ** 2))]
  })
  const line = (side: number) => ([x, half]: number[]) => `${x.toFixed(1)},${(center + side * half).toFixed(2)}`
  return `M${points.map(line(-1)).join('L')}L${points.reverse().map(line(1)).join('L')}Z`
}
