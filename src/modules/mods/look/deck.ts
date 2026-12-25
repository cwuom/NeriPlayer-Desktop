/**
 * 换歌时一起移动的一排封面
 *
 * 每张封面有一个固定的序号，弹簧的值是现在看着第几张。换了歌，正在放的那张就排到新的序号上，
 * 弹簧跟着过去；连着切几首时从现在的位置接着走，不会跳回去
 */
import { type CoverMotion, CoverSpring, poseToTransform } from './coverMotion'

export interface DeckCard { index: number, key: string, url: string }
export interface DeckSong { key: string, url: string }
export type DeckTurn = 'prev' | 'next' | 'neutral'

/** 离中间这么多张以外的都看不见 */
const REACH = 2

export class CoverDeck {
  private readonly spring = new CoverSpring()
  private cards: DeckCard[] = []
  private base = 0

  get isMoving(): boolean {
    return !this.spring.isResting
  }

  /** 正在放的是哪一首。第一次调用、同一首换了封面地址时不会动 */
  place(song: DeckSong, turn: DeckTurn, isAnimated: boolean): void {
    const current = this.cards.find(card => card.index === this.base)
    if (!current || current.key === song.key) {
      this.cards = [...this.cards.filter(card => card !== current), { index: this.base, ...song }]
      return
    }
    // 不知道是往哪边切的时候，当作放到了下一首
    this.base += turn === 'prev' ? -1 : 1
    this.cards = [...this.cards.filter(card => card.index !== this.base), { index: this.base, ...song }]
    this.spring.target = this.base
    if (!isAnimated) this.spring.settle()
    this.tidy()
  }

  advance(seconds: number, motion: CoverMotion): void {
    this.spring.tune(motion)
    this.spring.advance(seconds)
    if (!this.isMoving) this.tidy()
  }

  /** 走远了的不用再留着。停下来以后只剩正在放的那张 */
  private tidy(): void {
    const { value } = this.spring
    this.cards = this.cards.filter(card => card.index === this.base || (this.isMoving && Math.abs(card.index - value) < REACH))
  }

  /** 现在要画的封面。`beside` 说出前一首和后一首的封面，空着的一边不画 */
  shown(beside: Readonly<Record<'previous' | 'next', string>>): DeckCard[] {
    const sides = [
      { index: this.base - 1, key: 'previous', url: beside.previous }, { index: this.base + 1, key: 'next', url: beside.next },
    ]
    return [...this.cards, ...sides.filter(side => side.url && this.cards.every(card => card.index !== side.index))]
      .filter(card => card.url)
      .sort((a, b) => a.index - b.index)
  }

  isCurrent(card: DeckCard): boolean {
    return card.index === this.base
  }

  /** `size` 是封面的边长 */
  style(card: DeckCard, motion: CoverMotion, size: number): Record<string, string> {
    const at = card.index - this.spring.value
    const pose = motion.pose(at)
    return {
      transform: poseToTransform(pose, size),
      transformOrigin: `${pose.pivotX * 100}% ${pose.pivotY * 100}%`,
      opacity: String(pose.alpha),
      zIndex: String(motion.height(at)),
    }
  }
}
