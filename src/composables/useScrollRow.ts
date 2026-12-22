// 横向滚动行：两侧还有没有内容、翻一页。没有横向滚轮的鼠标只能靠翻页按钮看到装不下的部分
import { nextTick, onBeforeUnmount, onMounted, ref, type Ref } from 'vue'
import { shelfEdges, watchShelfRow } from '@/modules/layout/shelfEdges'

/** 翻页留一点重叠，上一页末尾的内容还看得见 */
const PAGE_RATIO = 0.85

export function useScrollRow(rowRef: Ref<HTMLElement | null>) {
  const canPrev = ref(false)
  const canNext = ref(false)
  let stopWatching: (() => void) | null = null

  function updateEdges() {
    if (!rowRef.value) return
    const edges = shelfEdges(rowRef.value)
    canPrev.value = edges.canPrev
    canNext.value = edges.canNext
  }

  function page(direction: 1 | -1) {
    const row = rowRef.value
    row?.scrollBy({ left: direction * row.clientWidth * PAGE_RATIO, behavior: 'smooth' })
  }

  /** 每页正好一屏的列表用这个，滚动吸附会对齐到列 */
  function pageBy(direction: 1 | -1) {
    const row = rowRef.value
    row?.scrollBy({ left: direction * row.clientWidth, behavior: 'smooth' })
  }

  onMounted(() => {
    void nextTick(updateEdges)
    // 行尺寸变化和内容增删都要重算：后者只改 scrollWidth，ResizeObserver 不会触发
    if (rowRef.value) stopWatching = watchShelfRow(rowRef.value, updateEdges)
  })
  onBeforeUnmount(() => stopWatching?.())

  return { canPrev, canNext, updateEdges, page, pageBy }
}
