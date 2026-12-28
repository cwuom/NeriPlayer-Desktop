// 音频纹理由实际 PCM 计算；一个窗口内所有着色器共用一份采样，每秒最多读取 30 次。
import { invoke } from '@tauri-apps/api/core'
import { BANDS, POINTS, type SoundFrame } from './sound'

const INTERVAL_MS = 1000 / 30
const STALE_MS = 250

function strip(value: unknown, length: number): Uint8Array | null {
  if (!Array.isArray(value) || value.length !== length) return null
  if (!value.every(byte => Number.isInteger(byte) && byte >= 0 && byte <= 255)) return null
  return Uint8Array.from(value)
}

export function decodeSoundFrame(value: unknown): SoundFrame | null {
  if (!value || typeof value !== 'object') return null
  const { bands, waveform } = value as Record<string, unknown>
  const spectrum = strip(bands, BANDS)
  const wave = strip(waveform, POINTS)
  return spectrum && wave ? { bands: spectrum, waveform: wave } : null
}

/** 由绘制帧驱动，不另开计时器。播放控制或长时间未绘制后，丢弃在途的旧数据。 */
export class LiveSoundFeed {
  private frame: SoundFrame | null = null
  private frameAt = -Infinity
  private requestedAt = -Infinity
  private readAt = -Infinity
  private revision: number | undefined
  private epoch = 0
  private pending = false

  constructor(
    private readonly request: () => Promise<unknown>,
    private readonly now: () => number = () => performance.now(),
  ) {}

  read(revision: number): SoundFrame | null {
    const now = this.now()
    if (this.revision !== revision || now - this.readAt > STALE_MS) {
      this.revision = revision
      this.epoch++
      this.frame = null
      this.requestedAt = -Infinity
    }
    this.readAt = now
    if (!this.pending && now - this.requestedAt >= INTERVAL_MS) {
      const epoch = this.epoch
      this.pending = true
      this.requestedAt = now
      void this.request().then(value => {
        if (epoch === this.epoch) {
          this.frame = decodeSoundFrame(value)
          this.frameAt = now
        }
      }, () => {
        if (epoch === this.epoch) this.frame = null
      }).finally(() => { this.pending = false })
    }
    return now - this.frameAt <= STALE_MS ? this.frame : null
  }
}

export const liveSound = new LiveSoundFeed(() => invoke<unknown>('get_live_sound_strips'))
