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

export interface LiveSoundFrame extends SoundFrame {
  generation: number
}

function generationOf(value: unknown): number | null {
  if (!value || typeof value !== 'object') return null
  const generation = (value as Record<string, unknown>).generation
  return typeof generation === 'number' && Number.isSafeInteger(generation) && generation >= 0 ? generation : null
}

export function decodeSoundFrame(value: unknown): LiveSoundFrame | null {
  if (!value || typeof value !== 'object') return null
  const generation = generationOf(value)
  if (generation === null) return null
  const { bands, waveform } = value as Record<string, unknown>
  const spectrum = strip(bands, BANDS)
  const wave = strip(waveform, POINTS)
  return spectrum && wave ? { generation, bands: spectrum, waveform: wave } : null
}

/** 由绘制帧驱动，不另开计时器。播放控制或长时间未绘制后，丢弃在途的旧数据。 */
export class LiveSoundFeed {
  private frame: LiveSoundFrame | null = null
  private frameAt = -Infinity
  private requestedAt = -Infinity
  private readAt = -Infinity
  private revision: number | undefined
  private epoch = 0
  private generation = -1
  private pending = false

  constructor(
    private readonly request: () => Promise<unknown>,
    private readonly now: () => number = () => performance.now(),
  ) {}

  /** 输出会话的重建及 seek 不一定来自前端命令。接到原生通知立即让旧数据及在途请求失效。 */
  observeGeneration(generation: unknown): void {
    if (generation !== null) {
      if (typeof generation !== 'number' || !Number.isSafeInteger(generation) || generation <= this.generation) return
      this.generation = generation
    }
    this.epoch++
    this.frame = null
    this.requestedAt = -Infinity
  }

  read(revision: number): LiveSoundFrame | null {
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
          const generation = generationOf(value)
          // 新会话的 IPC 回复可能先于状态事件到达，而旧会话的回复绝不能倒退。
          if (generation !== null && generation >= this.generation) {
            this.observeGeneration(generation)
            this.frame = decodeSoundFrame(value)
            this.frameAt = now
            this.requestedAt = now
          } else {
            this.frame = null
          }
        }
      }, () => {
        if (epoch === this.epoch) this.frame = null
      }).finally(() => { this.pending = false })
    }
    return now - this.frameAt <= STALE_MS ? this.frame : null
  }
}

export const liveSound = new LiveSoundFeed(() => invoke<unknown>('get_live_sound_strips'))
