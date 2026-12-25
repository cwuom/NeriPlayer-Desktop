// 着色器里的 `uniform shader spectrum;` 和 `uniform shader waveform;`，各是一条一个点高的图
//
// 电脑上还拿不到每一段频率有多响，这里按真实的音量和节拍估出一条差不多的，和手机端画预览图用的是同一个算法。
// 柱子会跟着音乐起落，但不能拿来认高低音

export const SPECTRUM = 'spectrum'
export const WAVEFORM = 'waveform'
export const BANDS = 64
export const POINTS = 128
const FOLLOW = 0.55
const PEAK_FALL = 0.006
const REFERENCE_FPS = 60

/** `place` 从低音到高音是 0 到 1 */
function band(place: number, seconds: number, level: number, beat: number): number {
  const slope = 1 - 0.55 * place
  const ripple = 0.72 + 0.16 * Math.sin(place * 23 + seconds * 2.3) + 0.12 * Math.sin(place * 61 - seconds * 3.7)
  const kick = beat * Math.exp(-place * 8) * 0.35
  return Math.min(1, Math.max(0, slope * ripple * level * 1.25 + kick))
}

/** `place` 从左到右是 0 到 1 */
function wave(place: number, seconds: number, level: number): number {
  const turn = 2 * Math.PI * place
  const shape = 0.6 * Math.sin(turn * 2) + 0.25 * Math.sin(turn * 5 + seconds) + 0.1 * Math.sin(turn * 11 - seconds * 2)
  return Math.min(1, Math.max(-1, level * shape))
}

/** 每个点四个字节，可以直接交给显卡 */
export class SoundStrips {
  private readonly bands = new Float32Array(BANDS)
  private readonly peaks = new Float32Array(BANDS)
  private readonly points = new Float32Array(POINTS)
  readonly spectrum = SoundStrips.opaque(BANDS)
  readonly waveform = SoundStrips.opaque(POINTS)

  private static opaque(width: number): Uint8Array {
    const pixels = new Uint8Array(width * 4)
    for (let at = 3; at < pixels.length; at += 4) pixels[at] = 255
    return pixels
  }

  /** 画面每走一帧就往听到的声音靠过去一点 */
  advance(seconds: number, time: number, level: number, beat: number): void {
    const frames = seconds * REFERENCE_FPS
    const follow = 1 - Math.pow(1 - FOLLOW, frames)
    for (let index = 0; index < BANDS; index++) {
      this.bands[index] += (band((index + 0.5) / BANDS, time, level, beat) - this.bands[index]) * follow
      this.peaks[index] = Math.max(this.bands[index], this.peaks[index] - PEAK_FALL * frames)
      this.spectrum[index * 4] = Math.round(this.bands[index] * 255)
      this.spectrum[index * 4 + 1] = Math.round(this.peaks[index] * 255)
    }
    for (let index = 0; index < POINTS; index++) {
      this.points[index] += (wave(index / POINTS, time, level) - this.points[index]) * follow
      this.waveform[index * 4] = Math.round((this.points[index] * 0.5 + 0.5) * 255)
    }
  }
}
