// 横向列表只生成看得到的列和右边一屏，往右滑时再补。生成过的不收回：
// 焦点、悬停都在原来的元素上，往回滑也不会先空一下
import { computed, onBeforeUnmount, onMounted, ref, type Ref } from 'vue'

/** 右边多备的屏数。翻一页之后，再下一页已经在了 */
const SCREENS_AHEAD = 1.5

/** 一行里至少要有多少列，才能盖住可见部分和备用的部分 */
export function columnsToRender(row: { scrollLeft: number; clientWidth: number; scrollWidth: number }, columns: number): number {
  if (columns <= 0 || !(row.scrollWidth > 0)) return 0
  const reach = row.scrollLeft + row.clientWidth * (1 + SCREENS_AHEAD)
  return Math.min(columns, Math.ceil(reach / (row.scrollWidth / columns)))
}

/**
 * @param getColumns 一共有多少列
 * @param getVisible 一屏最多几列，量到宽度之前按它准备
 */
export function useColumnWindow(rowRef: Ref<HTMLElement | null>, getColumns: () => number, getVisible: () => number) {
  const wanted = ref(Math.ceil(getVisible() * (1 + SCREENS_AHEAD)))
  const rendered = computed(() => Math.min(wanted.value, getColumns()))
  let resize: ResizeObserver | null = null

  function grow() {
    if (rowRef.value) wanted.value = Math.max(wanted.value, columnsToRender(rowRef.value, getColumns()))
  }

  onMounted(() => {
    if (!rowRef.value) return
    resize = new ResizeObserver(grow)
    resize.observe(rowRef.value)
  })
  onBeforeUnmount(() => resize?.disconnect())

  return { rendered, grow, growAll: () => { wanted.value = Infinity } }
}
