// 用户改过的值。改了马上显示，不等脚本。脚本这时候重画，带来的可能还是改之前的值，先不理它；
// 脚本给了别的值就听脚本的，没写值的控件一直是用户改成的样子
import type { PageBlock, PageValue, ValueBlock } from './model'
import { givenOf, isValueBlock, sameValue, shownOf, withValue } from './values'

/** 一直在打字时，脚本送来的最多也就晚这么多个字 */
const MAX_EARLIER = 32

/** `base` 是改之前的值，`held` 是脚本做到一半时又送来的旧值，做完了还是它才用 */
export interface PageEdit {
  readonly key: string
  readonly value: PageValue
  readonly base: PageValue
  readonly earlier: PageValue[]
  running: boolean
  held: PageValue
}

export class PageEdits {
  private readonly edits = new Map<string, PageEdit>()

  begin(block: ValueBlock, value: PageValue): PageEdit {
    const known = this.edits.get(block.key)
    const last = known?.running ? known : null
    const edit: PageEdit = {
      key: block.key,
      value: givenOf(withValue(block, value)) ?? value,
      base: last ? last.base : shownOf(block),
      earlier: last ? [...last.earlier, last.value].slice(-MAX_EARLIER) : [],
      running: true,
      held: null,
    }
    this.edits.set(block.key, edit)
    return edit
  }

  /** 重画出来的一块该显示什么 */
  readonly kept = (block: PageBlock): PageBlock => {
    const edit = this.edits.get(block.key)
    if (!edit) return block
    if (isValueBlock(block)) {
      const given = givenOf(block)
      const stale = this.isStale(edit, given)
      if (given == null || stale || sameValue(given, edit.value)) {
        edit.held = stale ? given : null
        return withValue(block, edit.value)
      }
    }
    this.edits.delete(block.key)
    return block
  }

  private isStale(edit: PageEdit, given: PageValue): boolean {
    if (given == null || !edit.running || sameValue(given, edit.value)) return false
    return sameValue(given, edit.base) || edit.earlier.some(value => sameValue(value, given))
  }

  /** 脚本处理完了。没做成时要换回原来的值，本来什么也没选的是 null。`undefined` 是不用换 */
  end(edit: PageEdit, done: boolean): PageValue | undefined {
    if (this.edits.get(edit.key) !== edit) return undefined
    edit.running = false
    if (done) return undefined
    this.edits.delete(edit.key)
    return edit.base
  }

  /** 做完以后过了一会儿脚本也没有再画，说明它不接受这次修改 */
  refused(edit: PageEdit): PageValue | undefined {
    if (edit.held == null || this.edits.get(edit.key) !== edit) return undefined
    this.edits.delete(edit.key)
    return edit.held
  }

  forget(key: string): void {
    this.edits.delete(key)
  }
}
