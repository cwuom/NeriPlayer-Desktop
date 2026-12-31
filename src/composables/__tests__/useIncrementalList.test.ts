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

  it('opens around a far row and fills in the rows before it while scrolling back', async () => {
    const source = shallowRef(rows(5000))
    const list = effectScope().run(() => useIncrementalList(() => source.value))!
    const shown = () => [list.startIndex.value, list.startIndex.value + list.visibleItems.value.length]
    expect(list.jumpTo(3000)).toBe(true)
    expect(shown()).toEqual([2950, 3050])
    expect(list.visibleItems.value[50]).toEqual({ id: 3000 })

    const rowHeight = 60
    list.onScrollBack(2980 * rowHeight, rowHeight)
    expect(shown()).toEqual([2850, 3050])
    // 直接拖滚动条到顶
    list.onScrollBack(0, rowHeight)
    expect(shown()).toEqual([0, 3050])
  })

  it('keeps a window in the middle reachable when songs around it change', async () => {
    const source = shallowRef(rows(5000))
    const list = effectScope().run(() => useIncrementalList(() => source.value))!
    list.jumpTo(3000)
    expect(list.ensureIndex(2900)).toBe(true)
    expect(list.startIndex.value).toBe(2880)

    source.value = source.value.slice(0, 200)
    await nextTick()
    expect(list.startIndex.value).toBe(100)
    expect(list.visibleItems.value).toHaveLength(100)
    source.value = rows(500, 9000)
    await nextTick()
    expect(list.startIndex.value).toBe(0)
    expect(list.jumpTo(500)).toBe(false)
  })

  it('shows a short list from its first row', () => {
    const source = shallowRef(rows(30))
    const list = effectScope().run(() => useIncrementalList(() => source.value))!
    list.jumpTo(20)
    expect(list.startIndex.value).toBe(0)
    expect(list.visibleItems.value).toHaveLength(30)
  })
})
