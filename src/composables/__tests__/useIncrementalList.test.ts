import { describe, expect, it } from 'vitest'
import { effectScope, nextTick, ref, shallowRef } from 'vue'
import { useIncrementalList } from '../useIncrementalList'

const rows = (count: number, from = 0) => Array.from({ length: count }, (_, index) => ({ id: from + index }))
/** 滚到底一次 */
const atBottom = { currentTarget: { scrollHeight: 1000, scrollTop: 900, clientHeight: 100 } } as unknown as Event

describe('useIncrementalList', () => {
  it('starts over when the first row is another object', async () => {
    const source = shallowRef(rows(500))
    const list = effectScope().run(() => useIncrementalList(() => source.value))!
    expect(list.visibleItems.value).toHaveLength(100)
    list.onScroll(atBottom)
    expect(list.visibleItems.value).toHaveLength(200)

    source.value = [...source.value]
    await nextTick()
    expect(list.visibleItems.value).toHaveLength(200)
    source.value = rows(500, 1000)
    await nextTick()
    expect(list.visibleItems.value).toHaveLength(100)
  })

  it('keeps what is unfolded while a keyed list is read again', async () => {
    const source = shallowRef(rows(500))
    const period = ref('week')
    const list = effectScope().run(() => useIncrementalList(() => source.value, () => period.value))!
    list.onScroll(atBottom)
    source.value = rows(500)
    await nextTick()
    expect(list.visibleItems.value).toHaveLength(200)

    period.value = 'all'
    await nextTick()
    expect(list.visibleItems.value).toHaveLength(100)
  })
})
