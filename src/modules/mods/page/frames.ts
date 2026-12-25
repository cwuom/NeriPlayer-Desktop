// 接管首页的页面最后画出来的样子。打开应用时先画它，脚本准备好了再换上新的，启动不会因为模组变慢。
// 脚本里的函数存不下来，它们的编号换成谁也不认识的，点到时应用会重新载入这一页
import { fieldsOf, isFields, listOf, type Fields } from '../read'
import { handlerFor, handlerOf } from './fields'

export const HOME_FRAME_KEY = 'neri:mod-home-frame'
/** 一屏看得到的也就这么多，再多只会让第一帧变慢 */
const MAX_BLOCKS = 16
const MAX_CHARS = 200_000
const SETTLE_MS = 1_000

export interface PageFrames {
  /** 从现在起画的都属于正登录着的账号 */
  begin: () => void
  read: () => Fields | null
  keep: (content: Fields) => void
}

/** 各用各的编号，点了其中一个时别的按钮不会也转起来。脚本给的都是正数，不会碰上 */
export function forgetHandlers(value: unknown): unknown {
  let next = -1
  const forget = (one: unknown): unknown => {
    if (handlerOf(one) != null) return handlerFor(next--)
    if (Array.isArray(one)) return one.map(forget)
    return isFields(one) ? Object.fromEntries(Object.entries(one).map(([name, item]) => [name, forget(item)])) : one
  }
  return forget(value)
}

type Store = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>

function writeFrame(store: Store, frame: Fields): void {
  try {
    const text = JSON.stringify(frame)
    if (text.length > MAX_CHARS) store.removeItem(HOME_FRAME_KEY)
    else store.setItem(HOME_FRAME_KEY, text)
  } catch {
    // 写不进去只是省不了下一次的等待
  }
}

function readFrame(store: Store): Fields {
  try {
    return fieldsOf(JSON.parse(store.getItem(HOME_FRAME_KEY) ?? 'null') as unknown)
  } catch {
    return {}
  }
}

/** `account` 是现在登录着的账号，`page` 是哪个模组哪一版的哪一页，对不上就不用 */
export function homeFrames(store: Store, account: () => string, page: () => string): PageFrames {
  let owner: string | null = null
  let waiting: Fields | null = null
  const begin = () => { owner ??= account() }
  const stamp = () => `${owner}/${page()}`

  function flush(): void {
    const last = waiting
    waiting = null
    // 这时候登录着的可能已经是另一个账号，它自己的那份不能被迟到的盖掉
    if (last && owner === account()) writeFrame(store, last)
  }

  return {
    begin,
    read: () => {
      begin()
      const frame = readFrame(store)
      return frame.stamp === stamp() ? frame : null
    },
    keep: (content) => {
      if (owner == null) return
      if (!waiting) setTimeout(flush, SETTLE_MS)
      waiting = { stamp: stamp(), title: content.title ?? null, blocks: forgetHandlers(listOf(content.blocks).slice(0, MAX_BLOCKS)) }
    },
  }
}
