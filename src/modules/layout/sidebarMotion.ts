type Animatable = Pick<HTMLElement, 'animate'>

export interface SidebarShift {
  /** 切换前画面上的侧栏宽度（CSS px）；动画中途反向时是当前走到的宽度 */
  from: number
  /** 新布局的侧栏宽度 */
  to: number
  nav: Animatable
  content: Animatable
  miniPlayer?: Animatable | null
}

// 与 --ease-emphasized 相同；三处共用一组参数，侧栏右缘与内容左缘始终贴合
const TIMING: KeyframeAnimationOptions = { duration: 260, easing: 'cubic-bezier(0.2, 0, 0, 1)' }

let running: Animation[] = []

/**
 * 侧栏收放、改宽度的过渡。布局在切换时已一次到位，这里只补画面：内容区用 transform 平移，
 * 不随侧栏宽度逐帧重排（页面里大量 auto-fill 网格和容器查询，重排一次就可能超过一帧）。
 * 侧栏与底栏脱离文档流且节点很少，直接动画 width 和 left。
 */
export function animateSidebarShift({ from, to, nav, content, miniPlayer }: SidebarShift, instant = false): void {
  running.forEach(animation => animation.cancel())
  running = []
  // Safari 13.1 之前没有 Web Animations，直接到位
  if (instant || from === to || typeof nav.animate !== 'function') return

  const started = running = [
    nav.animate([{ width: `${from}px` }, { width: `${to}px` }], TIMING),
    content.animate([{ transform: `translateX(${from - to}px)` }, { transform: 'translateX(0)' }], TIMING),
  ]
  if (miniPlayer) started.push(miniPlayer.animate([{ left: `${from}px` }, { left: `${to}px` }], TIMING))

  // 先停在起点，等新布局那一帧画完再走：那一帧最重，从点击时就计时会吃掉开头，看上去先顿一下再跳过去。
  // 第一次回调在那一帧绘制之前，第二次才在它之后
  started.forEach(animation => animation.pause())
  requestAnimationFrame(() => requestAnimationFrame(() => {
    // 等待期间又切换过的话，这一批已经取消，不能再播
    if (started === running) started.forEach(animation => animation.play())
  }))
}
