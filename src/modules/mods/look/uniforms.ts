// 着色器声明的 uniform 与模组给出的值。对不上声明的丢掉，不能因为一个写错的值整个效果都不画
import { numberOf } from '../read'
import { parseModColor } from './colors'

/** 名字对应几个浮点数，1 到 4 */
export type UniformSizes = Readonly<Record<string, number>>

function numbersOf(values: readonly unknown[]): number[] | null {
  const numbers = values.map(numberOf)
  return numbers.every((value): value is number => value !== null) ? numbers : null
}

/** 颜色按声明的长度取三个或四个 */
function wordsOf(text: string, size: number): number[] | null {
  const number = numberOf(text)
  if (number !== null) return [number]
  return parseModColor(text)?.slice(0, Math.max(3, Math.min(4, size))) ?? null
}

/** 数字、布尔、数字数组和颜色，都转成浮点数组 */
function floatsOf(value: unknown, size: number): number[] | null {
  if (Array.isArray(value)) return numbersOf(value)
  if (typeof value === 'boolean') return [value ? 1 : 0]
  return typeof value === 'string' ? wordsOf(value, size) : numbersOf([value])
}

export function uniformValues(sizes: UniformSizes, given: Readonly<Record<string, unknown>> | null): Record<string, number[]> {
  const values: Record<string, number[]> = {}
  for (const [name, value] of Object.entries(given ?? {})) {
    const size = Object.prototype.hasOwnProperty.call(sizes, name) ? sizes[name] : 0
    const floats = size ? floatsOf(value, size) : null
    if (floats?.length === size) values[name] = floats
  }
  return values
}

/** 应用每一帧给的值，和手机端的名字一样 */
export interface ShaderMoment {
  resolution: readonly [number, number]
  time: number
  level: number
  beat: number
  /** 播放页的强调色，取自封面 */
  accent: readonly number[]
  dark: boolean
}

/** 只给声明了、而且长度对得上的 */
export function momentValues(sizes: UniformSizes, moment: ShaderMoment): Record<string, readonly number[]> {
  const accent = [moment.accent[0], moment.accent[1], moment.accent[2], 1]
  const offered: Record<string, readonly number[]> = {
    resolution: moment.resolution,
    time: [moment.time],
    level: [moment.level],
    beat: [moment.beat],
    accent: accent.slice(0, sizes.accent === 3 ? 3 : 4),
    dark: [moment.dark ? 1 : 0],
    // Desktop 支持真实 PCM 频谱；旧宿主未设置该 uniform，默认值为 0。
    spectrumLive: [1],
  }
  return Object.fromEntries(Object.entries(offered).filter(([name, value]) => sizes[name] === value.length))
}

const FADE_SECONDS = 0.8
/** 显卡里的浮点数精度有限，时间每小时从头走一遍。从淡入结束的地方接着走，不会闪一下 */
const WRAP_SECONDS = 3600
const REFERENCE_FPS = 60
const LEVEL_FOLLOW = 0.12
const BEAT_DECAY = 0.88

/** 着色器的时钟。只在画的时候走，暂停以后从停下的地方接着走 */
export class ShaderClock {
  private elapsed = 0
  level = 0
  beat = 0

  get time(): number {
    return this.elapsed < WRAP_SECONDS ? this.elapsed : FADE_SECONDS + this.elapsed % WRAP_SECONDS
  }

  /** 节拍立刻起、慢慢落，和内置背景的观感一致。换算成和帧率无关的 */
  advance(seconds: number, level: number, beat: number): void {
    const frames = seconds * REFERENCE_FPS
    this.elapsed += seconds
    this.level += (level - this.level) * (1 - Math.pow(1 - LEVEL_FOLLOW, frames))
    this.beat = Math.max(beat, this.beat * Math.pow(BEAT_DECAY, frames))
  }

  /** 停播以后音量和节拍都落下来了，画面可以停在这一帧 */
  get isQuiet(): boolean {
    return this.level < 1e-3 && this.beat < 1e-3
  }
}
