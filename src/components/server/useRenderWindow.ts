import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'

const RENDER_CHUNK = 100
/** 离列表末尾还有这么远就先补一批，快速滚动时不会看到空白 */
const PRELOAD_MARGIN = '2000px 0px'
/** 定位当前歌曲时多渲染几行，居中后下面仍有内容 */
const LOCATE_BUFFER = 20

/**
 * 长列表分批渲染。用列表末尾的哨兵元素触发，不关心外面是哪个容器在滚动：
 * 同一个列表组件会放在音乐库、探索页和详情页里，它们的滚动容器各不相同
 *
 * @param getResetKey 换成另一份列表的依据；同一份列表刷新时不收回已经展开的部分
 */
export function useRenderWindow<T>(getItems: () => readonly T[], getResetKey: () => unknown) {
  const count = ref(RENDER_CHUNK)
  const sentinel = ref<HTMLElement | null>(null)
  const items = computed(() => getItems())
  const visibleItems = computed(() => items.value.slice(0, count.value))
  const hasMore = computed(() => count.value < items.value.length)
  let observer: IntersectionObserver | null = null

  watch(getResetKey, () => { count.value = RENDER_CHUNK })

  function observe(element: HTMLElement | null) {
    observer?.disconnect()
    observer = null
    if (!element || typeof IntersectionObserver === 'undefined') return
    observer = new IntersectionObserver((entries) => {
      if (!entries.some(entry => entry.isIntersecting)) return
      count.value += RENDER_CHUNK
      // 补完一批后哨兵可能仍在范围内，位置没有跨过边界就不会再次回调，重新观察一次
      void nextTick(() => observe(sentinel.value))
    }, { rootMargin: PRELOAD_MARGIN })
    observer.observe(element)
  }

  watch(sentinel, observe, { flush: 'post' })
  onBeforeUnmount(() => observer?.disconnect())

  /** 确保这一行已经渲染，返回它是否存在 */
  function ensureIndex(index: number): boolean {
    if (index < 0 || index >= items.value.length) return false
    if (index >= count.value) count.value = index + LOCATE_BUFFER
    return true
  }

  return { visibleItems, hasMore, sentinel, ensureIndex }
}
