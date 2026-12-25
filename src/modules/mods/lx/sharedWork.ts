interface Work<T> {
  answer: Promise<T | null>
  stop: AbortController
  waiting: number
  farewell?: ReturnType<typeof setTimeout>
}

/**
 * 同一个问题只查一遍，查询期间来问的人等同一个结果。结果交出去就不再保留，下次重新查。
 *
 * 等不及先走的人还会回来：平台自己也放不了时，会接着等刚才没查完的那次。
 * 所以没人等了也再查一会儿，还是没人来才算了
 */
export class SharedWork<T> {
  private readonly running = new Map<string, Work<T>>()

  constructor(private readonly lingerMs: number) {}

  /** 超过 `timeoutMs` 返回 null */
  async await(key: string, timeoutMs: number, start: (signal: AbortSignal) => Promise<T | null>): Promise<T | null> {
    const work = this.join(key, start)
    let timer: ReturnType<typeof setTimeout> | undefined
    let answered = false
    const late = new Promise<null>(done => { timer = setTimeout(() => done(null), timeoutMs) })
    try {
      return await Promise.race([work.answer.finally(() => { answered = true }), late])
    } finally {
      clearTimeout(timer)
      this.leave(key, work, answered)
    }
  }

  private join(key: string, start: (signal: AbortSignal) => Promise<T | null>): Work<T> {
    const known = this.running.get(key)
    const stop = new AbortController()
    const work = known ?? { answer: start(stop.signal), stop, waiting: 0 }
    this.running.set(key, work)
    work.waiting += 1
    clearTimeout(work.farewell)
    return work
  }

  private leave(key: string, work: Work<T>, answered: boolean): void {
    work.waiting -= 1
    if (answered) this.drop(key, work)
    else if (!work.waiting) {
      work.farewell = setTimeout(() => {
        this.drop(key, work)
        work.stop.abort()
      }, this.lingerMs)
    }
  }

  private drop(key: string, work: Work<T>): void {
    if (this.running.get(key) === work) this.running.delete(key)
  }
}
