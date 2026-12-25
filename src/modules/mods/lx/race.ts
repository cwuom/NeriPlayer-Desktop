/** `patienceMs` 内没有回音就换下一个一起问；有人答上来以后，再给排在前面的 `graceMs` */
export interface AttemptPace { patienceMs: number, graceMs: number, parallel: number }

class AttemptRace<C, T> {
  private readonly running = new Set<number>()
  private next = 0
  private best: { index: number, value: T } | null = null
  private timer: ReturnType<typeof setTimeout> | undefined
  private done = false

  constructor(
    private readonly candidates: readonly C[], private readonly pace: AttemptPace,
    private readonly ask: (candidate: C) => Promise<T | null>, private readonly settle: (value: T | null) => void,
  ) {}

  start(): void {
    if (this.next < this.candidates.length) {
      const index = this.next
      this.next += 1
      this.running.add(index)
      this.ask(this.candidates[index]).then(value => this.answered(index, value), () => this.answered(index, null))
    }
    if (this.running.size) this.waitForNext()
    else this.finish()
  }

  finish(): void {
    if (this.done) return
    this.done = true
    clearTimeout(this.timer)
    this.settle(this.best?.value ?? null)
  }

  private waitForNext(): void {
    clearTimeout(this.timer)
    if (this.next === this.candidates.length || this.running.size >= this.pace.parallel) return
    this.timer = setTimeout(() => this.start(), this.pace.patienceMs)
  }

  private answered(index: number, value: T | null): void {
    if (this.done) return
    this.running.delete(index)
    if (value !== null) this.found(index, value)
    else if (!this.best) this.start()
    // 前面还有没回答的，多等一会儿也许能拿到更好的
    if (this.best && !this.someoneBetter(this.best.index)) this.finish()
  }

  private found(index: number, value: T): void {
    if (this.best && index > this.best.index) return
    if (!this.best) {
      clearTimeout(this.timer)
      this.timer = setTimeout(() => this.finish(), this.pace.graceMs)
    }
    this.best = { index, value }
  }

  private someoneBetter(index: number): boolean {
    return [...this.running].some(other => other < index)
  }
}

/**
 * 按 `candidates` 的先后提问，靠前的更好，返回最好的答案。
 * 前一个失败就马上问下一个；前一个迟迟不回答，下一个也开始问，不会一直干等
 */
export function firstAnswer<C, T>(
  candidates: readonly C[], pace: AttemptPace, ask: (candidate: C) => Promise<T | null>, signal?: AbortSignal,
): Promise<T | null> {
  return new Promise(settle => {
    const race = new AttemptRace(candidates, pace, ask, settle)
    signal?.addEventListener('abort', () => race.finish(), { once: true })
    race.start()
  })
}
