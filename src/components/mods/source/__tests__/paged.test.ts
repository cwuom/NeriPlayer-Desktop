import { describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'
import type { ModPage } from '@/modules/mods/source/collections'
import { flushPromises } from '@/stores/__tests__/storeTestUtils'
import { usePagedContent, type PagedContent } from '../usePagedContent'

// 单独在作用域里用，没有组件，缓存页面的两个回调不会触发
vi.mock('vue', async original => ({ ...await original<typeof import('vue')>(), onActivated: () => {}, onDeactivated: () => {} }))

type Load = (page: number, key: string | null) => Promise<ModPage<number[]>>

function setup(load: Load, delayMs = 0) {
  const key = ref<string | null>('a')
  const scope = effectScope()
  let content!: PagedContent<number[]>
  scope.run(() => {
    content = usePagedContent<number[]>({
      key: () => key.value, load: page => load(page, key.value), size: value => value.length, delayMs: () => delayMs,
      join: (old, next) => [...new Set([...old, ...next])],
    })
  })
  return { key, scope, content }
}

describe('paged content', () => {
  it('joins pages and stops when a page brings nothing new', async () => {
    const load = vi.fn<Load>(async page => ({ value: page === 1 ? [1, 2] : page === 2 ? [2, 3] : [3], hasMore: true }))
    const { content, scope } = setup(load)
    expect(content.loading.value).toBe(true)
    await flushPromises()
    content.more()
    content.more()
    await flushPromises()
    expect([content.value.value, content.hasMore.value, load.mock.calls.length]).toEqual([[1, 2, 3], true, 2])
    content.more()
    await flushPromises()
    expect([content.value.value, content.hasMore.value]).toEqual([[1, 2, 3], false])
    content.more()
    expect(load).toHaveBeenCalledTimes(3)
    content.refresh()
    expect(content.value.value).toEqual([1, 2, 3])
    await flushPromises()
    expect(content.value.value).toEqual([1, 2])
    scope.stop()
  })

  it('ignores answers that come after the content changed', async () => {
    const waiting: Array<(value: ModPage<number[]>) => void> = []
    const { key, content, scope } = setup(() => new Promise(resolve => waiting.push(resolve)))
    key.value = 'b'
    await nextTick()
    waiting[1]({ value: [2], hasMore: false })
    waiting[0]({ value: [1], hasMore: true })
    await flushPromises()
    expect([content.value.value, content.hasMore.value, content.loading.value]).toEqual([[2], false, false])
    key.value = null
    await nextTick()
    expect([content.value.value, content.loading.value]).toEqual([null, false])
    content.refresh()
    expect(waiting).toHaveLength(2)
    scope.stop()
  })

  it('asks for the page that failed again', async () => {
    let broken = false
    const load = vi.fn<Load>(async (page) => {
      if (broken) throw new Error('down')
      return { value: [page], hasMore: true }
    })
    const { content, scope } = setup(load)
    await flushPromises()
    broken = true
    content.more()
    await flushPromises()
    expect([(content.error.value as Error).message, content.value.value]).toEqual(['down', [1]])
    content.more()
    expect(load).toHaveBeenCalledTimes(2)
    broken = false
    content.retry()
    await flushPromises()
    expect([content.error.value, content.value.value]).toEqual([null, [1, 2]])
    scope.stop()
  })

  it('waits while someone is still typing', async () => {
    vi.useFakeTimers()
    const load = vi.fn<Load>(async () => ({ value: [1], hasMore: false }))
    const { key, content, scope } = setup(load, 300)
    vi.advanceTimersByTime(200)
    key.value = 'ab'
    await nextTick()
    vi.advanceTimersByTime(299)
    expect([load.mock.calls.length, content.loading.value]).toEqual([0, true])
    vi.advanceTimersByTime(1)
    expect(load.mock.calls).toEqual([[1, 'ab']])
    scope.stop()
    vi.useRealTimers()
  })
})
