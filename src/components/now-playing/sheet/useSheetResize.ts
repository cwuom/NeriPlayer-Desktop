// 「更多」面板的尺寸过渡：进出子视图时从旧尺寸长到新尺寸；子视图先显示加载、数据到了又变高时，
// 从画面上此刻的尺寸接着长过去，不再先缩成一条再瞬间弹开
import { onBeforeUnmount, type Ref } from 'vue'

const RESIZE_MS = 340

interface Size { width: number; height: number }

const painted = (element: HTMLElement): Size => ({ width: element.offsetWidth, height: element.offsetHeight })
const differs = (a: number, b: number) => Math.abs(a - b) >= 2

export function useSheetResize(sheetRef: Readonly<Ref<HTMLElement | null>>) {
  /** 换页前或上一次量到的面板尺寸 */
  let size: Size | null = null
  let content: HTMLElement | null = null
  /** 量 size 时内容有多高；动画期间面板的高度由动画给，只能靠内容判断要不要重新量 */
  let contentHeight = 0
  let animation: Animation | null = null
  /** 换到这个子视图后用户还没碰过它：这期间变高变矮都是内容到货。碰过之后是用户自己展开、拉高，直接跟手 */
  let settling = false
  const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(onContentResize)

  function stop() {
    animation?.cancel()
    animation = null
    if (content) content.style.width = ''
  }

  function measure(sheet: HTMLElement): Size {
    stop()
    contentHeight = content?.offsetHeight ?? 0
    return size = painted(sheet)
  }

  function animateFrom(sheet: HTMLElement, from: Size) {
    const to = measure(sheet)
    if (!differs(from.width, to.width) && !differs(from.height, to.height)) return
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return
    // 内容直接按最终宽度排好，面板变宽时露出来就行，文字不用每帧重新折行
    if (content) content.style.width = `${content.offsetWidth}px`
    const frame = ({ width, height }: Size) => ({ width: `${width}px`, height: `${height}px`, overflow: 'hidden' })
    const run = animation = sheet.animate([frame(from), frame(to)], {
      duration: RESIZE_MS,
      easing: getComputedStyle(sheet).getPropertyValue('--spring-soft').trim() || 'ease-out',
    })
    run.onfinish = () => { if (animation === run) stop() }
  }

  function onContentResize() {
    const sheet = sheetRef.value
    if (!sheet || !content || !size || !differs(content.offsetHeight, contentHeight)) return
    if (settling) animateFrom(sheet, animation ? painted(sheet) : size)
    else measure(sheet)
  }

  /** 旧内容离开之前调用，记下此刻的尺寸 */
  function beforeSwitch() {
    observer?.disconnect()
    settling = false
    size = sheetRef.value && painted(sheetRef.value)
  }

  /** 新内容插入、面板宽度的样式也更新之后调用 */
  function afterSwitch(next: HTMLElement) {
    content = next
    if (!sheetRef.value || !size) return
    animateFrom(sheetRef.value, size)
    settling = true
    observer?.observe(next)
  }

  /** 用户在面板里按下鼠标或按键 */
  function touched() {
    settling = false
  }

  onBeforeUnmount(() => {
    observer?.disconnect()
    stop()
  })

  return { beforeSwitch, afterSwitch, touched }
}
