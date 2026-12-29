// 着色器的 spectrum 和 waveform 各是一条一个点高的图。
// R 分别是 0..255 的频带响度和以 128 为静音的波形；频谱 G 是保持后逐渐下降的峰值。
export const SPECTRUM = 'spectrum'
export const WAVEFORM = 'waveform'
export const BANDS = 64
export const POINTS = 128
const PEAK_FALL = 0.006 * 60 * 255

export interface SoundFrame {
  bands: Uint8Array
  waveform: Uint8Array
}

/** 每个点四个字节，可以直接交给显卡。原生分析已经按时间平滑，不再合成或重抹频谱。 */
export class SoundStrips {
  private readonly peaks = new Float32Array(BANDS)
  readonly spectrum = SoundStrips.opaque(BANDS, 0)
  readonly waveform = SoundStrips.opaque(POINTS, 128)

  private static opaque(width: number, red: number): Uint8Array {
    const pixels = new Uint8Array(width * 4)
    for (let at = 0; at < pixels.length; at += 4) {
      pixels[at] = red
      pixels[at + 3] = 255
    }
    return pixels
  }

  advance(seconds: number, frame: SoundFrame | null): void {
    for (let index = 0; index < BANDS; index++) {
      const level = frame?.bands[index] ?? 0
      this.peaks[index] = frame ? Math.max(level, this.peaks[index] - PEAK_FALL * seconds) : 0
      this.spectrum[index * 4] = level
      this.spectrum[index * 4 + 1] = Math.round(this.peaks[index])
    }
    for (let index = 0; index < POINTS; index++) this.waveform[index * 4] = frame?.waveform[index] ?? 128
  }
}
