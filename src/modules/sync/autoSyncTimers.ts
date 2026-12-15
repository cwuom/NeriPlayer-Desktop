// 自动同步的延时任务。按到期时刻记录，轻量模式释放页面时交给原生端，重建后接着计时

export type AutoSyncTimer = 'debounce' | 'historyBatch' | 'historyProgress' | 'periodic'
/** 各延时任务的到期时刻（Unix 毫秒） */
export type AutoSyncDeadlines = Partial<Record<AutoSyncTimer, number>>

interface Entry {
  dueAt: number
  handle: ReturnType<typeof setTimeout> | null
}

export class AutoSyncTimers {
  private readonly entries = new Map<AutoSyncTimer, Entry>()
  private running = false

  constructor(
    private readonly fire: (timer: AutoSyncTimer) => void,
    private readonly now: () => number = Date.now,
  ) {}

  /** 接回上一个页面没到期的任务。start() 之前只记录不计时，释放时照样交出去 */
  restore(deadlines: AutoSyncDeadlines | undefined) {
    for (const [timer, dueAt] of Object.entries(deadlines ?? {}) as [AutoSyncTimer, number][]) {
      if (Number.isFinite(dueAt)) this.arm(timer, dueAt)
    }
  }

  /** 同步配置就绪后开始计时；已过期的任务立即触发 */
  start() {
    this.running = true
    for (const [timer, entry] of this.entries) this.arm(timer, entry.dueAt)
  }

  /** 已有同类任务时保持原到期时刻（批量窗口从第一条修改开始计时） */
  schedule(timer: AutoSyncTimer, delayMs: number) {
    if (!this.entries.has(timer)) this.arm(timer, this.now() + delayMs)
  }

  /** 重新计时（防抖） */
  reschedule(timer: AutoSyncTimer, delayMs: number) {
    this.arm(timer, this.now() + delayMs)
  }

  cancel(timer: AutoSyncTimer) {
    this.clearHandle(timer)
    this.entries.delete(timer)
  }

  deadlines(): AutoSyncDeadlines {
    return Object.fromEntries([...this.entries].map(([timer, entry]) => [timer, entry.dueAt]))
  }

  dispose() {
    for (const timer of [...this.entries.keys()]) this.cancel(timer)
    this.running = false
  }

  private arm(timer: AutoSyncTimer, dueAt: number) {
    this.clearHandle(timer)
    const handle = this.running
      ? setTimeout(() => {
        this.entries.delete(timer)
        this.fire(timer)
      }, Math.max(0, dueAt - this.now()))
      : null
    this.entries.set(timer, { dueAt, handle })
  }

  private clearHandle(timer: AutoSyncTimer) {
    const handle = this.entries.get(timer)?.handle
    if (handle) clearTimeout(handle)
  }
}
