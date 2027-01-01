// 横向滚动行：两侧还有没有内容、翻一页。没有横向滚轮的鼠标只能靠翻页按钮看到装不下的部分
import { nextTick, onBeforeUnmount, onMounted, ref, type Ref } from 'vue'
import { shelfEdges, watchShelfRow } from '@/modules/layout/shelfEdges'

/** 翻页留一点重叠，上一页末尾的内容还看得见 */
const PAGE_RATIO = 0.85
/** 指针离开后这么久没再滚，就当惯性滚动停了 */
const GLIDE_END_MS = 200

/**
 * 指针或焦点在 [area] 里时，把这一排记作 data-live。没有这个标记的一排不单独占画布，见 restingRow.scss。
 * 翻页按钮也要算在 [area] 里：点下去才变成可滚动的，WebKit 会把这次滚动截断。
 * 惯性没停就移出去也一样，等它停下来再去掉
 */
export function keepRowLive(row: HTMLElement, area: HTMLElement = row): () => void {
  let timer = 0
  let isPointed = false
  let isFocused = false
  let isMoving = false
  const apply = () => {
    if (isPointed || isFocused) row.dataset.live = ''
    else if (!isMoving) delete row.dataset.live
  }
  const listeners: [HTMLElement, string, () => void][] = [
    [area, 'pointerenter', () => { isPointed = true; apply() }],
    [area, 'pointerleave', () => { isPointed = false; apply() }],
    [area, 'focusin', () => { isFocused = true; apply() }],
    [area, 'focusout', () => { isFocused = false; apply() }],
    [row, 'scroll', () => {
      isMoving = true
      window.clearTimeout(timer)
      timer = window.setTimeout(() => { isMoving = false; apply() }, GLIDE_END_MS)
    }],
  ]
  for (const [target, type, listener] of listeners) target.addEventListener(type, listener, { passive: true })
  return () => {
    window.clearTimeout(timer)
    for (const [target, type, listener] of listeners) target.removeEventListener(type, listener)
  }
}

export function useScrollRow(rowRef: Ref<HTMLElement | null>) {
  const canPrev = ref(false)
  const canNext = ref(false)
  let stopWatching: (() => void) | null = null
  let stopLive: (() => void) | null = null

  function updateEdges() {
    if (!rowRef.value) return
    const edges = shelfEdges(rowRef.value)
    canPrev.value = edges.canPrev
    canNext.value = edges.canNext
  }

  function scrollByWidths(widths: number) {
    const row = rowRef.value
    row?.scrollBy({ left: widths * row.clientWidth, behavior: 'smooth' })
  }

  const page = (direction: 1 | -1) => scrollByWidths(direction * PAGE_RATIO)

  /** 每页正好一屏的列表用这个，滚动吸附会对齐到列 */
  const pageBy = (direction: 1 | -1) => scrollByWidths(direction)

  onMounted(() => {
    void nextTick(updateEdges)
    // 行尺寸变化和内容增删都要重算：后者只改 scrollWidth，ResizeObserver 不会触发
    if (!rowRef.value) return
    stopWatching = watchShelfRow(rowRef.value, updateEdges)
    stopLive = keepRowLive(rowRef.value, rowRef.value.closest('section') ?? undefined)
  })
  onBeforeUnmount(() => {
    stopWatching?.()
    stopLive?.()
  })

  return { canPrev, canNext, updateEdges, page, pageBy }
}
