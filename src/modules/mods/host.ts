// 模组交给界面做的事。权限、次数和用户是不是刚点过，后端都核对过了，这里只管做。
// 每个领域各自登记自己的一组，名字和后端 broker/table.rs 里的一样
import { DECLINED, ModFailure, toModFailure } from './failure'

export interface ModAsk {
  modId: string
  modName: string
  /** 模组不再等了，窗口要收走 */
  signal: AbortSignal
}

/** 抛出 `ModFailure` 说明做不到，返回的东西会变成 JSON 交给脚本 */
export type ModOperation = (input: ModInput, ask: ModAsk) => unknown
/** 脚本写的，每一项都可能缺或者类型不对 */
export type ModInput = Record<string, unknown>
export type ModOperations = Record<string, ModOperation>

const operations = new Map<string, ModOperation>()

/** 返回的函数用来撤掉这一组 */
export function registerModOperations(table: ModOperations): () => void {
  for (const [name, operation] of Object.entries(table)) operations.set(name, operation)
  return () => {
    for (const [name, operation] of Object.entries(table)) {
      if (operations.get(name) === operation) operations.delete(name)
    }
  }
}

export async function runModOperation(name: string, input: unknown, ask: ModAsk): Promise<unknown> {
  const operation = operations.get(name)
  if (!operation) throw new ModFailure(`${name} is not available on this device`)
  const fields = input && typeof input === 'object' ? input as ModInput : {}
  return await operation(fields, ask) ?? null
}

/** 等 `work` 做完，模组中途不等了就算用户没答应 */
export function whileAsked<T>(signal: AbortSignal, work: Promise<T>): Promise<T> {
  if (signal.aborted) return Promise.reject(new ModFailure('cancelled', DECLINED))
  return new Promise((resolve, reject) => {
    signal.addEventListener('abort', () => reject(new ModFailure('cancelled', DECLINED)), { once: true })
    work.then(resolve, error => reject(toModFailure(error)))
  })
}
