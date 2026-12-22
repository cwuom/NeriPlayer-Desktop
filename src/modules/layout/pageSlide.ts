// 播放页从窗口底部滑上来、再滑下去，和封面飞行同时起步、同时停稳。
// 用脚本动画而不是 CSS 过渡类：起步时机要和封面对齐，中途反向也要从当时的位置接着走
import { FLIGHT_EASING, FLIGHT_MS, motionDisabled } from './coverFlight'
import { playOncePainted } from './playOncePainted'

const BELOW = 'translateY(100%)'
let shown: { page: HTMLElement; motion: Animation } | null = null
/** 收起途中又点开：旧页面会先被移除，新页面从它当时的位置接着往上走 */
let resumeFrom: number | null = null

const topOf = (page: HTMLElement) => page.getBoundingClientRect().top

function slide(page: HTMLElement, from: string, to: string): Animation {
  const motion = page.animate([{ transform: from }, { transform: to }], { duration: FLIGHT_MS, easing: FLIGHT_EASING, fill: 'forwards' })
  playOncePainted(motion)
  return motion
}

/** 点开播放页时先调用，此刻正在收起的旧页面还在 */
export function keepPagePosition(): void {
  resumeFrom = shown?.page.isConnected ? topOf(shown.page) : null
}

/** <transition> 的进场钩子 */
export function slidePageIn(element: Element, done: () => void): void {
  const page = element as HTMLElement
  const from = resumeFrom === null ? BELOW : `translateY(${resumeFrom}px)`
  resumeFrom = null
  if (motionDisabled()) return done()
  const motion = slide(page, from, 'none')
  shown = { page, motion }
  motion.finished.then(() => {
    // 停稳后撤掉动画，页面不再单独占着一层，也不影响里面固定定位的弹层
    motion.cancel()
    done()
  }, () => undefined)
}

/** <transition> 的离场钩子；还在上滑就从当时的位置往回走 */
export function slidePageOut(element: Element, done: () => void): void {
  const page = element as HTMLElement
  if (motionDisabled()) return done()
  const from = `translateY(${topOf(page)}px)`
  if (shown?.page === page) shown.motion.cancel()
  const motion = slide(page, from, BELOW)
  shown = { page, motion }
  motion.finished.then(done, () => undefined)
}
