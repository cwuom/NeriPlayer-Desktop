export type Settled<R> = { value: R } | { error: unknown }

/** 同时最多做 `size` 件，结果和 `items` 一一对应，做不成的那件不影响别的 */
export async function inParallel<T, R>(items: readonly T[], size: number, work: (item: T) => Promise<R>): Promise<Settled<R>[]> {
  const results: Settled<R>[] = []
  let next = 0
  async function run(): Promise<void> {
    while (next < items.length) {
      const index = next++
      results[index] = await work(items[index]).then(value => ({ value }), error => ({ error }))
    }
  }
  await Promise.all(Array.from({ length: Math.min(size, items.length) }, run))
  return results
}
