// 大列表分块渲染：首屏只渲染一批行，滚动接近底部再扩容。
// 歌单/队列可达上千行，一次性渲染会拖垮首帧布局与滚动
// （WebKitGTK 上尤甚）；本地歌单页已有同款模式，这里抽成共享实现
import { computed, ref, watch } from 'vue'

const RENDER_CHUNK = 100
// 距底部剩余高度小于该值时预扩一批；阈值太小时快速甩动会先看到底部空白
const SCROLL_PRELOAD_PX = 2400
// 定位当前曲目时目标行多带一段缓冲，居中后下方仍有内容
const LOCATE_BUFFER = 20

/**
 * @param getSource 完整列表的读取函数（搜索过滤后的列表或原始数组）。
 *                  列表内容变化（搜索、加载完成、清空）时窗口自动重置
 * @param getResetKey 换成另一份列表的依据（排序方式、时间范围）；不传时看第一项是不是同一个对象。
 *                  会在后台整份重读的列表必须传，否则每次重读都收回已展开的部分，滚动位置跟着跳
 */
export function useIncrementalList<T>(getSource: () => readonly T[], getResetKey?: () => unknown) {
  const source = computed(() => getSource())
  const renderCount = ref(RENDER_CHUNK)
  // 只有 jumpTo 会让窗口从中间开始，前面的行由调用方用等高的留白占住
  const startIndex = ref(0)
  const visibleItems = computed(() => source.value.slice(startIndex.value, renderCount.value))
  const hasMore = computed(() => renderCount.value < source.value.length)

  // 窗口至少一批：短列表之后原地追加（队列 push）时，新行不用等滚动就能显示。
  // 换成另一份列表（搜索过滤、切歌单）时重置；同一份列表重算出新数组（收藏、刷新）时保留已展开的部分
  watch(getResetKey ?? (() => source.value[0]), () => {
    renderCount.value = RENDER_CHUNK
    startIndex.value = 0
  })
  // 行数收缩（删除/清空）时窗口跟着收到新长度，已展开的部分保留，滚动位置不跳
  watch(
    () => source.value.length,
    (len) => {
      if (len < renderCount.value) {
        renderCount.value = Math.max(RENDER_CHUNK, len)
        startIndex.value = Math.min(startIndex.value, Math.max(0, len - RENDER_CHUNK))
      }
    },
  )

  function expand(extra = RENDER_CHUNK) {
    if (!hasMore.value) return
    renderCount.value = Math.min(source.value.length, renderCount.value + extra)
  }

  /** 绑定到滚动容器：接近底部时自动扩容 */
  function onScroll(e: Event) {
    const el = e.currentTarget as HTMLElement | null
    if (!el || !hasMore.value) return
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - SCROLL_PRELOAD_PX) {
      expand()
    }
  }

  /** 前面没渲染的行露出来之前补上；行高一致时留白缩短的高度正好等于补上的行，滚动位置不跳 */
  function onScrollBack(scrollTop: number, rowHeight: number) {
    if (startIndex.value === 0 || !(rowHeight > 0)) return
    const first = Math.max(0, Math.floor((scrollTop - SCROLL_PRELOAD_PX) / rowHeight))
    if (first < startIndex.value) startIndex.value = Math.min(first, Math.max(0, startIndex.value - RENDER_CHUNK))
  }

  /** 首次打开时直接从目标行附近开始渲染，不必先渲染它前面的几千行 */
  function jumpTo(index: number): boolean {
    if (index < 0 || index >= source.value.length) return false
    startIndex.value = Math.max(0, index - RENDER_CHUNK / 2)
    renderCount.value = Math.max(RENDER_CHUNK, Math.min(source.value.length, index + RENDER_CHUNK / 2))
    return true
  }

  /** 确保真实索引已渲染（定位当前曲目用），返回该行是否可达 */
  function ensureIndex(index: number): boolean {
    if (index < 0 || index >= source.value.length) return false
    if (index < startIndex.value) startIndex.value = Math.max(0, index - LOCATE_BUFFER)
    if (index >= renderCount.value) {
      renderCount.value = Math.min(source.value.length, index + LOCATE_BUFFER)
    }
    return true
  }

  return { visibleItems, startIndex, hasMore, expand, onScroll, onScrollBack, jumpTo, ensureIndex }
}
