const LIMIT = 2
const REST_MS = 10 * 60 * 1000
/** 这么久没有回音才算让人干等 */
const SLOW_MS = 2_000

/**
 * 记住哪些问法总是没有回音。
 *
 * 同一种问法连续两次让人干等，之后十分钟排到最后，别的都不行才轮到它。
 * 很快就报错的不算：换下一个只差一次往返，而且多半只是这一首歌没有
 */
export class SlowAttempts {
  private readonly records = new Map<string, { times: number, at: number }>()

  constructor(private readonly now: () => number = Date.now) {}

  answered(key: string): void {
    this.records.delete(key)
  }

  gaveUp(key: string, startedAt: number): void {
    if (this.now() - startedAt < SLOW_MS) return
    this.records.set(key, { times: (this.records.get(key)?.times ?? 0) + 1, at: this.now() })
  }

  /** 过了十分钟会再试一次，还是没有回音就马上重新排到最后 */
  isSlow(key: string): boolean {
    const record = this.records.get(key)
    return !!record && record.times >= LIMIT && this.now() - record.at < REST_MS
  }
}
