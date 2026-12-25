// 一个平台账号和应用的收藏已经对上了哪些。只有两边都见过的歌（`shared`）才可能是在其中一边被取消的
import { fieldsOf } from '../read'

export interface LikeLedger {
  account: string
  shared: ReadonlySet<string>
  /** 没告诉成的，以及当时想要的是喜欢还是不喜欢：说不定已经写进去了，也说不定没有 */
  failed: ReadonlyMap<string, boolean>
  /** 收藏太多时一次核对不完，下次从第几首接着来 */
  next: number
}
export interface LikeChange { id: string, liked: boolean, told: boolean }
/** `add` 和 `remove` 是要在应用里跟着改的 */
export interface LikeNews { add: string[], remove: string[], ledger: LikeLedger }
type Ids = Pick<ReadonlySet<string>, 'has'>

export const emptyLedger = (account: string): LikeLedger => ({ account, shared: new Set(), failed: new Map(), next: 0 })

/** 换了账号、没有记录和读不懂的，都从头对起。从头对只会往两边添，不会删 */
export function readLedger(text: string | null, account: string): LikeLedger {
  let book
  try {
    book = fieldsOf(JSON.parse(text ?? 'null'))
  } catch {
    return emptyLedger(account)
  }
  if (book.account !== account) return emptyLedger(account)
  const failed = Object.entries(fieldsOf(book.failed)).filter((entry): entry is [string, boolean] => typeof entry[1] === 'boolean')
  return {
    account,
    shared: new Set(Array.isArray(book.shared) ? book.shared.filter(id => typeof id === 'string') : []),
    failed: new Map(failed),
    next: Number.isSafeInteger(book.next) ? Math.max(0, book.next as number) : 0,
  }
}

export const ledgerText = ({ account, shared, failed, next }: LikeLedger): string =>
  JSON.stringify({ account, shared: [...shared], failed: Object.fromEntries(failed), next })

/** 要告诉平台的变化。`resting` 是这次打开以后已经失败过的，不自己重试，用户改了主意才再送 */
export function changesOf(ledger: LikeLedger, local: ReadonlyMap<string, unknown>, resting: ReadonlyMap<string, boolean>): LikeChange[] {
  const { shared, failed } = ledger
  const changed = (id: string, liked: boolean): LikeChange => ({ id, liked, told: !failed.has(id) })
  const added = [...local.keys()].filter(id => !shared.has(id) || failed.has(id)).map(id => changed(id, true))
  const removed = [...new Set([...shared, ...failed.keys()])].filter(id => !local.has(id)).map(id => changed(id, false))
  return [...added, ...removed].filter(({ id, liked }) => resting.get(id) !== liked)
}

function without<K, V>(map: ReadonlyMap<K, V>, gone: (key: K) => boolean): Map<K, V> {
  return new Map([...map].filter(([key]) => !gone(key)))
}

export function done(ledger: LikeLedger, { id, liked }: LikeChange): LikeLedger {
  const shared = new Set(ledger.shared)
  if (liked) shared.add(id)
  else shared.delete(id)
  return { ...ledger, shared, failed: without(ledger.failed, key => key === id) }
}

/** 平台那边本来就没有的歌，取消没成功也没有关系 */
export function missed(ledger: LikeLedger, { id, liked }: LikeChange): LikeLedger {
  const failed = without(ledger.failed, key => key === id)
  if (liked || ledger.shared.has(id)) failed.set(id, liked)
  return { ...ledger, failed }
}

/** `answers` 是平台现在的样子，它没说的不在里面 */
export function compared(ledger: LikeLedger, answers: ReadonlyMap<string, boolean>, local: Ids): LikeNews {
  const { shared, failed } = ledger
  const told = [...answers.keys()]
  const liked = told.filter(id => answers.get(id))
  const gone = told.filter(id => !answers.get(id))
  const absent = new Set(gone.filter(id => !local.has(id)))
  const agreed = new Set([...liked.filter(id => local.has(id)), ...absent])
  return {
    add: liked.filter(id => !local.has(id) && !shared.has(id) && !failed.has(id)),
    remove: gone.filter(id => local.has(id) && shared.has(id) && !failed.has(id)),
    ledger: {
      ...ledger,
      shared: new Set([...shared, ...agreed].filter(id => !absent.has(id))),
      failed: without(failed, id => agreed.has(id)),
    },
  }
}
