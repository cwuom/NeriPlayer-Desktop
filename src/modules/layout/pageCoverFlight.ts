// 歌单封面跟着切页走：点开时从卡片飞到详情页的大封面，返回时再飞回原来那张卡片。
// 详情还在加载时封面先停在大封面的位置，图到了原地换上
import { CoverFlight, predictHeroCover, restingRect, snapshotCover, type CoverRect } from './coverFlight'

/** 点开过的那张卡片；返回时据此找到飞回去的位置 */
interface Trip {
  source: HTMLElement
  from: string
  to: string
}

const HERO_SELECTOR = '.hero-cover'
const FAILED_SELECTOR = '.state-center .retry-btn'
const HERO_RADIUS = '24px'
/** 接口再慢也不会一直盖着一张封面 */
const WAIT_MS = 4000
/** 详情页已经显示、但它没有封面图时，不再多等 */
const IMAGE_WAIT_MS = 700

let trip: Trip | null = null
let flight: CoverFlight | null = null
/** 还原被藏起来的卡片封面；很快就返回时由返回的那段飞行提前接手，不让计时中途把它露出来 */
let revealSource = () => {}
let stopWatchingScroll = () => {}

const titlebarHeight = () => document.querySelector<HTMLElement>('.content-drag-strip')?.offsetHeight ?? 56

/** 点开歌单时调用；source 是卡片上的封面。常驻在侧栏里的封面传 stays，飞走后原位仍要有图 */
export function departCover(source: HTMLElement | null, from: string, to: string, stays = false): void {
  flight?.dispose()
  revealSource()
  trip = null
  flight = CoverFlight.launch(snapshotCover(source))
  const content = document.querySelector<HTMLElement>('main.content')
  if (!flight || !source || !content) return
  trip = { source, from, to }
  if (!stays) hideWhileLeaving(source)
  void flight.flyTo(predictHeroCover(content.getBoundingClientRect(), window.innerWidth, titlebarHeight()), HERO_RADIUS)
}

/** 首页由 keep-alive 留着，藏起来的封面要还回去 */
function hideWhileLeaving(source: HTMLElement) {
  source.dataset.coverLanding = ''
  const timer = setTimeout(() => revealSource(), 400)
  revealSource = () => {
    clearTimeout(timer)
    delete source.dataset.coverLanding
    revealSource = () => {}
  }
}

/** 路由刚变、旧页面还在时调用：从详情页回到来处，封面从大图起飞 */
export function leavePage(content: HTMLElement | null, from: string, to: string): void {
  if (!content || trip?.to !== from) return
  if (trip.from !== to) {
    trip = null
    // 封面还在半路就去了别的页面，没有地方可落
    void flight?.dismiss()
    return
  }
  flight?.dispose()
  flight = takeOffFromHero(content.querySelector<HTMLElement>(HERO_SELECTOR))
}

/** 大图已经滚出画面时不飞 */
function takeOffFromHero(hero: HTMLElement | null): CoverFlight | null {
  const snapshot = snapshotCover(hero)
  if (!hero || !snapshot || snapshot.rect.top + snapshot.rect.height <= titlebarHeight()) return null
  const next = CoverFlight.launch(snapshot)
  if (next) hero.dataset.coverLanding = ''
  return next
}

/** 新页面插入后调用 */
export function enterPage(page: Element, path: string): void {
  stopWatchingScroll()
  if (!flight || flight.finished || !trip) return
  if (path !== trip.from && path !== trip.to) {
    void flight.dismiss()
    return
  }
  dismissOnScroll(flight)
  if (path === trip.to) void waitForHero(page, flight)
  else returnToCard(trip.source, flight)
}

/** 副本钉在窗口上，不跟页面滚动。封面还没落稳用户就滚走了，副本会一直盖着别的内容，这时直接放手 */
function dismissOnScroll(current: CoverFlight) {
  const onWheel = ({ deltaY }: WheelEvent) => {
    if (deltaY === 0) return
    stopWatchingScroll()
    void current.dismiss()
  }
  window.addEventListener('wheel', onWheel, { passive: true })
  stopWatchingScroll = () => {
    window.removeEventListener('wheel', onWheel)
    stopWatchingScroll = () => {}
  }
}

function returnToCard(source: HTMLElement, current: CoverFlight) {
  trip = null
  revealSource()
  if (source.isConnected && onScreen(restingRect(source))) void current.land(source)
  else void current.dismiss()
}

function onScreen({ left, top, width, height }: CoverRect): boolean {
  const visibleWidth = Math.min(left + width, window.innerWidth) - Math.max(left, 0)
  const visibleHeight = Math.min(top + height, window.innerHeight) - Math.max(top, 0)
  return Math.min(visibleWidth, visibleHeight) > 0
}

type HeroState = 'ready' | 'waiting' | 'missing'

function heroState(page: Element, hero: HTMLElement | null, heroSince: number): HeroState {
  if (!page.isConnected || page.querySelector(FAILED_SELECTOR)) return 'missing'
  const image = hero?.querySelector('img')
  if (image?.complete && image.naturalWidth > 0) return 'ready'
  return performance.now() - heroSince > IMAGE_WAIT_MS ? 'missing' : 'waiting'
}

async function waitForHero(page: Element, current: CoverFlight) {
  const deadline = performance.now() + WAIT_MS
  let heroSince = Number.POSITIVE_INFINITY
  while (performance.now() < deadline && !current.finished) {
    const hero = page.querySelector<HTMLElement>(HERO_SELECTOR)
    if (hero) heroSince = Math.min(heroSince, performance.now())
    const state = heroState(page, hero, heroSince)
    if (state === 'ready' && hero) return current.land(hero)
    if (state === 'missing') break
    await new Promise(resolve => requestAnimationFrame(resolve))
  }
  await current.dismiss()
}
