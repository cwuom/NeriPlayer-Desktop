// 音乐情绪的类型、配色与轮廓（对齐 Android MusicMood / MoodPalette / SwellCharacter）

/** 顺序就是占比相同时的先后，与后端一致 */
export const MUSIC_MOODS = [
  'happy', 'energetic', 'euphoric', 'passionate', 'confident', 'sweet', 'romantic', 'healing', 'relaxed',
  'calm', 'dreamy', 'longing', 'lonely', 'sad', 'heartbroken', 'melancholy', 'tense',
] as const

export type MusicMood = typeof MUSIC_MOODS[number]
export const INSIGHT_SOURCES = ['netease', 'local'] as const
export type InsightSource = typeof INSIGHT_SOURCES[number]

export interface MoodShare {
  mood: MusicMood
  /** 同一首歌的占比之和为 1 */
  weight: number
}

export interface TrackMood {
  moods: MoodShare[]
  /** 情绪之外的原文标签，例如曲风与场景 */
  tags: string[]
  bpm: number | null
  source: InsightSource
  supplement: InsightSource | null
}

export function normalizeInsightSource(value: unknown): InsightSource {
  return value === 'local' ? 'local' : 'netease'
}

/** OKLCH 的色相、彩度与相对明度；基准明度随深浅主题变化，见 global.scss 的 --mood-lightness */
const PALETTE: Record<MusicMood, readonly [hue: number, chroma: number, lightness: number]> = {
  happy: [88, 0.155, 0.05],
  energetic: [55, 0.165, 0],
  euphoric: [338, 0.185, 0],
  passionate: [28, 0.18, -0.04],
  confident: [303, 0.17, 0],
  sweet: [2, 0.12, 0.03],
  romantic: [12, 0.16, 0],
  healing: [150, 0.125, 0],
  relaxed: [180, 0.105, 0],
  calm: [215, 0.09, 0],
  dreamy: [292, 0.12, 0.02],
  longing: [320, 0.105, 0],
  lonely: [268, 0.105, 0],
  sad: [248, 0.125, 0],
  heartbroken: [356, 0.135, -0.06],
  melancholy: [276, 0.06, 0],
  tense: [112, 0.135, 0],
}

/** CSS 颜色；null 表示归并的其余情绪 */
export function moodColor(mood: MusicMood | null): string {
  if (!mood) return 'color-mix(in srgb, var(--md-on-surface) 22%, transparent)'
  const [hue, chroma, lightness] = PALETTE[mood]
  return `oklch(calc(var(--mood-lightness) + ${lightness}) ${chroma} ${hue})`
}

/** 隆起的轮廓：起势到顶的位置、顶部饱满程度、高度倍率 */
type Swell = readonly [rise: number, crest: number, height: number]

const SURGE: Swell = [0.22, 2.4, 1]
const BLOOM: Swell = [0.42, 1.7, 0.9]
const DRIFT: Swell = [0.5, 1.2, 0.7]
const EBB: Swell = [0.28, 1, 0.84]

const SWELLS: Record<MusicMood, Swell> = {
  happy: BLOOM,
  energetic: SURGE,
  euphoric: SURGE,
  passionate: SURGE,
  confident: SURGE,
  sweet: BLOOM,
  romantic: BLOOM,
  healing: DRIFT,
  relaxed: DRIFT,
  calm: DRIFT,
  dreamy: DRIFT,
  longing: EBB,
  lonely: EBB,
  sad: EBB,
  heartbroken: EBB,
  melancholy: EBB,
  tense: SURGE,
}

export function smoothStep(value: number): number {
  const clamped = Math.min(1, Math.max(0, value))
  return clamped * clamped * (3 - 2 * clamped)
}

/** 情绪轮廓在 position（0..1）处的高度，0..1 */
export function moodLift(mood: MusicMood | null, position: number): number {
  if (position <= 0 || position >= 1) return 0
  const [rise, crest, height] = mood ? SWELLS[mood] : BLOOM
  const slope = position < rise ? position / rise : (1 - position) / (1 - rise)
  return (1 - (1 - smoothStep(slope)) ** crest) * height
}
