// 封面飞行：同一张封面从一处移到另一处（播放条 ↔ 播放页、歌单卡片 ↔ 歌单详情页）。
// 飞的是盖在最上层的一张副本，只动 transform，走合成层，不受下面页面切换和加载的影响；
// 途中可以随时改道，新的一段从当前画面位置接着飞，不会跳

export interface CoverRect { left: number; top: number; width: number; height: number }

export interface CoverSnapshot {
  rect: CoverRect
  borderRadius: string
  src: string
}

const FLIGHT_MS = 480
const FADE_MS = 180
/** 落稳后副本盖在真封面上淡出：黑胶盘面、阴影这些副本上没有的部分跟着浮出来 */
const SETTLE_MS = 200
const FALLBACK_EASING = 'cubic-bezier(0.22, 1, 0.36, 1)'
/** 和详情页的样式对应：.detail-view 的左右留白、.detail-hero 的上留白、.hero-cover 的尺寸 */
const HERO = { gutter: [18, 0.032, 44], size: [156, 0.2, 232], maxWidth: 1480, offsetTop: 20 } as const

const clamp = (min: number, value: number, max: number) => Math.min(max, Math.max(min, value))

/** 详情页还没加载出来时封面会落在哪；点下去就能立刻起飞，不用等接口 */
export function predictHeroCover(content: CoverRect, viewportWidth: number, titlebarHeight: number): CoverRect {
  const gutter = clamp(HERO.gutter[0], viewportWidth * HERO.gutter[1], HERO.gutter[2])
  const inner = content.width - gutter * 2
  const size = clamp(HERO.size[0], inner * HERO.size[1], HERO.size[2])
  return {
    left: content.left + gutter + Math.max(0, (inner - HERO.maxWidth) / 2),
    top: content.top + titlebarHeight + HERO.offsetTop,
    width: size,
    height: size,
  }
}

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

/** 不受祖先位移影响的位置：播放页还在往上滑、详情页还在进场时，也能拿到停稳后的坐标 */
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
  return clamp(0, radius, Math.min(width, height) / 2)
}

function motionDisabled(): boolean {
  return document.hidden
    || window.matchMedia('(prefers-reduced-motion: reduce)').matches
    || document.documentElement.classList.contains('nvidia-compat')
}

export class CoverFlight {
  private readonly layer: HTMLElement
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
    const image = document.createElement('img')
    image.src = snapshot.src
    image.referrerPolicy = 'no-referrer'
    this.layer.append(image)
    this.place(snapshot.rect)
    this.layer.style.borderRadius = snapshot.borderRadius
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
    const easing = getComputedStyle(document.documentElement).getPropertyValue('--spring-soft').trim() || FALLBACK_EASING
    const timing: KeyframeAnimationOptions = { duration: FLIGHT_MS, easing }
    this.motion = this.layer.animate([{ transform: flightTransform(from, rect) }, { transform: 'none' }], timing)
    // 圆角会跟着缩放变形，按起始比例补回来；单独一段动画，不把位移拖回主线程
    const scale = from.width / rect.width
    this.corner = this.layer.animate(
      [{ borderRadius: `${radius / scale}px` }, { borderRadius }],
      timing,
    )
    this.layer.style.borderRadius = borderRadius
    return this.motion.finished.then(() => undefined, () => undefined)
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

  /** 目的地没有出现、不在画面里，或者被滚走了：原地淡出，真封面马上显示，之后也不再落地 */
  async dismiss(): Promise<void> {
    if (this.done) return
    this.done = true
    this.release()
    await this.layer.animate([{ opacity: 1 }, { opacity: 0 }], { duration: FADE_MS, easing: 'ease-out', fill: 'forwards' })
      .finished.catch(() => undefined)
    this.layer.remove()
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
    return { rect, borderRadius: `${this.shownRadius(rect)}px`, src: this.layer.querySelector('img')!.src }
  }

  /** 画面上此刻的圆角：半路上它在起点和终点之间，还跟着副本一起缩放着 */
  private shownRadius(shown: CoverRect): number {
    return radiusInPixels(getComputedStyle(this.layer).borderRadius, this.destination) * (shown.width / this.destination.width)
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
