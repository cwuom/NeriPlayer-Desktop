// 等着用户回答的窗口。一次只问一个，后来的排队；带内容块的弹窗里点了什么又要问时，可以叠一层在它上面
import { shallowRef } from 'vue'

export interface DeskEntry<T> {
  readonly id: number
  readonly modId: string
  readonly content: T
  /** 只有带内容块的弹窗上面能再叠一个，而且要是同一个模组的 */
  readonly holds: boolean
  /** 空就是关掉了，什么也没选 */
  reply: (answer: unknown) => void
}

interface Waiting { modId: string, start: () => void }

let nextId = 1

export class AskDesk<T> {
  /** 从下往上，最后一个在最上面 */
  readonly open = shallowRef<DeskEntry<T>[]>([])
  private readonly waiting: Waiting[] = []

  /** 用户回答了或者模组不等了才结束。`signal` 中断时窗口收走 */
  ask(modId: string, content: T, holds: boolean, signal: AbortSignal): Promise<unknown> {
    return new Promise((resolve) => {
      const queued: Waiting = { modId, start: () => this.show(modId, content, holds, signal, resolve) }
      if (signal.aborted) return resolve(null)
      if (this.hasRoom(modId)) return queued.start()
      this.waiting.push(queued)
      signal.addEventListener('abort', () => {
        const at = this.waiting.indexOf(queued)
        if (at < 0) return
        this.waiting.splice(at, 1)
        resolve(null)
      }, { once: true })
    })
  }

  private show(modId: string, content: T, holds: boolean, signal: AbortSignal, resolve: (answer: unknown) => void): void {
    const stacked = this.open.value.length > 0
    const entry: DeskEntry<T> = {
      id: nextId++, modId, content, holds: holds && !stacked,
      reply: answer => {
        if (!this.open.value.includes(entry)) return
        this.open.value = this.open.value.filter(one => one !== entry)
        resolve(answer)
        this.next()
      },
    }
    this.open.value = [...this.open.value, entry]
    signal.addEventListener('abort', () => entry.reply(null), { once: true })
  }

  private hasRoom(modId: string): boolean {
    const [below, above] = this.open.value
    return !below || (!above && below.holds && below.modId === modId)
  }

  private next(): void {
    const at = this.waiting.findIndex(({ modId }) => this.hasRoom(modId))
    if (at >= 0) this.waiting.splice(at, 1)[0].start()
  }
}
