/**
 * 记录每个着色器试画的结果
 *
 * 着色器写坏了可能让整个页面卡死或者崩溃。所以第一次画之前先记一笔，平稳画过一阵才算通过；
 * 页面在这期间没了的话，下次打开时那一笔还在，对应的效果就不再启用
 */
const STORAGE_KEY = 'mod-effect-trials'

interface LedgerRecord {
  passed: string[]
  stopped: string[]
  trials: string[]
  /** 每个模组是哪一份、什么时候打开的。换了一份或者重新打开过，停掉的效果再给一次机会 */
  stamps: Record<string, string>
}

type Store = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>

const namesOf = (value: unknown): string[] =>
  (Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [])

function parse(text: string | null): LedgerRecord {
  try {
    const saved = JSON.parse(text ?? '{}') as Partial<LedgerRecord> | null
    return {
      passed: namesOf(saved?.passed), stopped: namesOf(saved?.stopped), trials: namesOf(saved?.trials),
      stamps: { ...saved?.stamps },
    }
  } catch {
    return { passed: [], stopped: [], trials: [], stamps: {} }
  }
}

const added = (list: string[], key: string): string[] => (list.includes(key) ? list : [...list, key])
const without = (list: string[], key: string): string[] => list.filter(item => item !== key)

export class EffectLedger {
  private record: LedgerRecord
  /** 上次试画到一半页面就没了的 */
  readonly interrupted: readonly string[]
  /** 每个效果现在有几处在画。页面重新来过时，旧的那处可能后收尾，不能把新的那一笔也划掉 */
  private readonly users = new Map<string, number>()

  constructor(private readonly store: Store, private readonly onStopped: (stopped: ReadonlySet<string>) => void = () => {}) {
    this.record = parse(store.getItem(STORAGE_KEY))
    this.interrupted = this.record.trials
    if (this.interrupted.length) {
      this.change({ stopped: [...new Set([...this.record.stopped, ...this.interrupted])], trials: [] })
    } else this.onStopped(this.stopped)
  }

  get stopped(): ReadonlySet<string> {
    return new Set(this.record.stopped)
  }

  /** 编译之前调用。返回 false 时没能记上，不要画；返回 true 以后要 `end` 一次 */
  begin(key: string): boolean {
    if (!this.record.passed.includes(key) && !this.change({ trials: added(this.record.trials, key) })) {
      this.record.trials = without(this.record.trials, key)
      return false
    }
    this.users.set(key, (this.users.get(key) ?? 0) + 1)
    return true
  }

  isOnTrial(key: string): boolean {
    return this.record.trials.includes(key)
  }

  /** 平稳地画过一阵了 */
  pass(key: string): void {
    if (this.record.passed.includes(key)) return
    this.change({ trials: without(this.record.trials, key), passed: added(this.record.passed, key) })
  }

  /** 其中一处不再画了。还没有通过的话，等所有的都不画了才算试完 */
  end(key: string): void {
    const left = (this.users.get(key) ?? 1) - 1
    if (left > 0) {
      this.users.set(key, left)
      return
    }
    this.users.delete(key)
    if (this.isOnTrial(key)) this.change({ trials: without(this.record.trials, key) })
  }

  stop(key: string): void {
    const { trials, passed, stopped } = this.record
    this.change({ trials: without(trials, key), passed: without(passed, key), stopped: added(stopped, key) })
  }

  /** 好好关掉页面时调用，不算没收尾 */
  settle(): void {
    if (this.record.trials.length) this.change({ trials: [] })
  }

  /** 告诉它现在装着哪些模组。重新打开或更新过的，之前停掉的效果都再给一次机会 */
  know(stamps: Record<string, string>): void {
    const before = this.record.stamps
    const isKept = (key: string): boolean => {
      const modId = key.split('/')[0]
      return before[modId] !== undefined && before[modId] === stamps[modId]
    }
    if (JSON.stringify(before) === JSON.stringify(stamps)) return
    this.change({
      stamps, passed: this.record.passed.filter(isKept), stopped: this.record.stopped.filter(isKept),
      trials: this.record.trials.filter(isKept),
    })
  }

  private change(part: Partial<LedgerRecord>): boolean {
    const before = this.record.stopped.join('\n')
    this.record = { ...this.record, ...part }
    if (part.stopped && part.stopped.join('\n') !== before) this.onStopped(this.stopped)
    return this.save()
  }

  private save(): boolean {
    try {
      this.store.setItem(STORAGE_KEY, JSON.stringify(this.record))
      return true
    } catch {
      return false
    }
  }
}
