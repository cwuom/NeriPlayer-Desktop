// 封面飞行：同一张封面从一处移到另一处（播放条 ↔ 播放页）。
// 飞的是盖在最上层的一张副本，只动 transform 和 opacity，走合成层，不受下面页面切换和加载的影响；
// 途中可以随时改道，新的一段从当前画面位置接着飞，不会跳

import { playOncePainted } from './playOncePainted'

export interface CoverRect { left: number; top: number; width: number; height: number }

export interface CoverSnapshot {
  rect: CoverRect
  borderRadius: string
  src: string
}

export const FLIGHT_MS = 480
/** 落稳后副本盖在真封面上淡出：黑胶盘面、阴影这些副本上没有的部分跟着浮出来 */
const SETTLE_MS = 200
/** 慢慢起步、软着陆：合成器接手前总会晚一两帧，开头太陡的话第一眼就已经跳出去一大截。
 *  不能用 linear()：WebKit 会把它放在主线程上跑，播放页挂载时封面就停在半路 */
export const FLIGHT_EASING = 'cubic-bezier(0.34, 0.06, 0.1, 1)'

/** 相差不到一个像素就当是同一处 */
export function sameRect(a: CoverRect, b: CoverRect): boolean {
  return (['left', 'top', 'width', 'height'] as const).every(side => Math.abs(a[side] - b[side]) < 1)
}

/** 元素停在 to 时，要画成 from 的样子需要的变换 */
export function flightTransform(from: CoverRect, to: CoverRect): string {
  const x = from.left - to.left
  const y = from.top - to.top
  return `translate3d(${x}px, ${y}px, 0) scale(${from.width / to.width}, ${from.height / to.height})`
}

/** 不受祖先位移影响的位置：播放页还在往上滑时，也能拿到停稳后的坐标 */
export function restingRect(element: HTMLElement): CoverRect {
  let left = 0
  let top = 0
  for (let node: HTMLElement | null = element; node; node = node.offsetParent as HTMLElement | null) {
    left += node.offsetLeft + (node === element ? 0 : node.clientLeft)
    top += node.offsetTop + (node === element ? 0 : node.clientTop)
  }
  for (let node = element.parentElement; node; node = node.parentElement) {
    left -= node.scrollLeft
    top -= node.scrollTop
  }
  return { left, top, width: element.offsetWidth, height: element.offsetHeight }
}

export function snapshotCover(element: HTMLElement | null): CoverSnapshot | null {
  const image = element?.querySelector('img')
  if (!element || !image?.src) return null
  const { left, top, width, height } = element.getBoundingClientRect()
  return width > 0 ? { rect: { left, top, width, height }, borderRadius: getComputedStyle(element).borderRadius, src: image.currentSrc || image.src } : null
}

/** 圆角换算成像素。动画走到一半时算出来的值可能是「calc(20% + 10px)」；四个角都一样，只看第一个 */
export function radiusInPixels(value: string, { width, height }: CoverRect): number {
  let radius = 0
  for (const [, sign, amount, unit] of value.split(/ (?![^(]*\))/)[0].matchAll(/([+-]?)\s*([\d.]+)(px|%)/g)) {
    radius += Number(amount) * (unit === '%' ? width / 100 : 1) * (sign === '-' ? -1 : 1)
  }
  return Math.min(Math.max(radius, 0), Math.min(width, height) / 2)
}

export function motionDisabled(): boolean {
  return document.hidden
    || window.matchMedia('(prefers-reduced-motion: reduce)').matches
    || document.documentElement.classList.contains('nvidia-compat')
}

/** 圆角在合成层上没法直接动画：叠两张同样的图，下面那张圆角大、一直不透明，上面那张圆角小，靠淡入或淡出换过去 */
interface Corners { round: HTMLImageElement; sharp: HTMLImageElement }

/** 圆角跟着图一起缩放，所以换圆角要赶在图还小的时候 */
const CORNER_FADE = {
  sharpen: { duration: FLIGHT_MS * 0.4, delay: 0 },
  soften: { duration: FLIGHT_MS * 0.4, delay: FLIGHT_MS * 0.2 },
} as const

function flightImage(src: string): HTMLImageElement {
  const image = document.createElement('img')
  image.src = src
  image.referrerPolicy = 'no-referrer'
  return image
}

export class CoverFlight {
  private readonly layer: HTMLElement
  private readonly corners: Corners
  private target: HTMLElement | null = null
  private motion: Animation | null = null
  private corner: Animation | null = null
  private destination: CoverRect
  private done = false

  private constructor(snapshot: CoverSnapshot) {
    this.destination = snapshot.rect
    this.layer = document.createElement('div')
    this.layer.className = 'cover-flight'
    this.layer.setAttribute('aria-hidden', 'true')
    this.corners = { round: flightImage(snapshot.src), sharp: flightImage(snapshot.src) }
    this.layer.append(this.corners.round, this.corners.sharp)
    this.place(snapshot.rect)
    const radius = radiusInPixels(snapshot.borderRadius, snapshot.rect)
    this.roundCorners(radius, radius)
    document.body.append(this.layer)
  }

  /** 关掉了动效时返回 null，调用方直接显示最终画面 */
  static launch(snapshot: CoverSnapshot | null): CoverFlight | null {
    return snapshot && !motionDisabled() ? new CoverFlight(snapshot) : null
  }

  get finished(): boolean { return this.done }

  /** 飞到指定位置停住，还不落地 */
  flyTo(rect: CoverRect, borderRadius: string): Promise<void> {
    // 起点的位置和圆角都要在撤掉旧动画之前量
    const from = this.layer.getBoundingClientRect()
    const radius = this.shownRadius(from)
    this.motion?.cancel()
    this.corner?.cancel()
    this.destination = rect
    this.place(rect)
    const timing: KeyframeAnimationOptions = { duration: FLIGHT_MS, easing: FLIGHT_EASING }
    this.motion = this.layer.animate([{ transform: flightTransform(from, rect) }, { transform: 'none' }], timing)
    // 圆角会跟着缩放变形，起始圆角按起始比例补回来
    this.fadeCorners(radius * (rect.width / from.width), radiusInPixels(borderRadius, rect))
    return this.motion.finished.then(() => undefined, () => undefined)
  }

  private fadeCorners(from: number, to: number): void {
    this.roundCorners(Math.max(from, to), Math.min(from, to))
    this.layer.style.borderRadius = `${to}px`
    const sharpen = to < from
    this.corners.sharp.style.opacity = sharpen ? '1' : '0'
    this.corner = this.corners.sharp.animate(
      [{ opacity: sharpen ? 0 : 1 }, { opacity: sharpen ? 1 : 0 }],
      { ...CORNER_FADE[sharpen ? 'sharpen' : 'soften'], fill: 'backwards' },
    )
    if (this.motion) playOncePainted(this.motion, this.corner)
  }

  private roundCorners(round: number, sharp: number): void {
    this.corners.round.style.borderRadius = `${round}px`
    this.corners.sharp.style.borderRadius = `${sharp}px`
    this.layer.style.borderRadius = `${sharp}px`
  }

  /** 落到真正的封面上：途中藏起它，停稳后换回来 */
  async land(target: HTMLElement): Promise<void> {
    if (this.done) return
    this.release()
    this.target = target
    target.dataset.coverLanding = ''
    const rect = restingRect(target)
    // 已经在往这里飞（或停在这里）就等它到，不重新起步
    const arriving = sameRect(rect, this.destination) && this.motion
      ? this.motion.finished.then(() => undefined, () => undefined)
      : this.flyTo(rect, getComputedStyle(target).borderRadius)
    const current = this.motion
    await arriving
    if (this.motion === current && !this.done) await this.settle(target)
  }

  private async settle(target: HTMLElement): Promise<void> {
    this.done = true
    // 真封面立刻完整显示，不走它自己的淡入，否则副本撤走时会透一下
    target.dataset.coverLanding = 'landed'
    await this.layer.animate([{ opacity: 1 }, { opacity: 0 }], { duration: SETTLE_MS, easing: 'ease-in-out', fill: 'forwards' })
      .finished.catch(() => undefined)
    this.layer.remove()
    if (this.target === target && target.dataset.coverLanding === 'landed') this.release()
  }

  dispose(): void {
    // 已经落稳、只剩淡出：下一段飞行从真封面起步，这里直接撤掉
    if (this.done) {
      this.layer.remove()
      return
    }
    this.done = true
    this.release()
    // 真正的封面先画出来再撤副本，中间不会空一帧
    requestAnimationFrame(() => this.layer.remove())
  }

  /** 此刻画面上的样子，给反向的下一段飞行当起点 */
  snapshot(): CoverSnapshot {
    const { left, top, width, height } = this.layer.getBoundingClientRect()
    const rect = { left, top, width, height }
    return { rect, borderRadius: `${this.shownRadius(rect)}px`, src: this.corners.round.src }
  }

  /** 画面上此刻的圆角：两张图各占多少按上面那张的透明度算，再跟着副本一起缩放 */
  private shownRadius(shown: CoverRect): number {
    const { round, sharp } = this.corners
    const [large, small] = [round, sharp].map(image => parseFloat(image.style.borderRadius))
    const opacity = getComputedStyle(sharp).opacity
    const shownSharp = opacity === '' ? 1 : Number(opacity)
    return (large + (small - large) * shownSharp) * (shown.width / this.destination.width)
  }

  private release(): void {
    if (this.target) delete this.target.dataset.coverLanding
    this.target = null
  }

  private place(rect: CoverRect): void {
    Object.assign(this.layer.style, {
      left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, height: `${rect.height}px`,
    })
  }
}
