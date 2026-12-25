// 模组调音量的分寸：调低随意，调高全部模组合起来一秒一次、一次最多十分之一，免得突然很响
import { ModFailure } from '../failure'

const RISE_STEP = 0.1
const RISE_EVERY_MS = 1_000
const CHANGES_PER_SECOND = 10

export const roundedVolume = (volume: number): number => Math.round(volume * 1_000) / 1_000

export class VolumeGate {
  private raisedAt = -Infinity
  private readonly changes = new Map<string, number[]>()

  constructor(private readonly now: () => number = () => Date.now()) {}

  /** 这次真正能调到多少。太频繁时抛出 */
  next(modId: string, current: number, wanted: number): number {
    if (!(wanted >= 0 && wanted <= 1)) throw new ModFailure('the volume must be between 0 and 1')
    this.count(modId)
    if (wanted <= current) return wanted
    if (this.now() - this.raisedAt < RISE_EVERY_MS) return current
    this.raisedAt = this.now()
    return Math.min(wanted, current + RISE_STEP)
  }

  private count(modId: string): void {
    const recent = (this.changes.get(modId) ?? []).filter(at => this.now() - at < 1_000)
    if (recent.length >= CHANGES_PER_SECOND) throw new ModFailure('the volume is changing too often')
    this.changes.set(modId, [...recent, this.now()])
  }
}
