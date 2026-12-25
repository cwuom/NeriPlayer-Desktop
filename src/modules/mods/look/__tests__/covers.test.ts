import { describe, expect, it } from 'vitest'
import type { ModCoverMotion, ModCoverPose } from '../../types'
import { CoverMotion, CoverSpring, poseToTransform } from '../coverMotion'
import { coverStyle } from '../coverStyles'
import { CoverDeck } from '../deck'

const spec = (over: Partial<ModCoverMotion> = {}): ModCoverMotion =>
  ({ style: null, always: true, stiffness: null, damping: null, top: null, poses: [], ...over })
const pose = (at: number, over: Partial<ModCoverPose> = {}): ModCoverPose =>
  ({ at, x: at, y: 0, scale: 1, rotate: 0, rotateX: 0, rotateY: 0, alpha: 1, pivotX: 0.5, pivotY: 0.5, ...over })
const STYLES = ['slide', 'cards', 'stack', 'cube', 'flip', 'flow', 'zoom', 'fade']

describe('cover motion', () => {
  it.each(STYLES)('%s rests in the middle and is gone two covers away', name => {
    const motion = new CoverMotion(spec({ style: name }))
    expect(motion.pose(0)).toMatchObject({ x: 0, y: 0, scale: 1, rotate: 0, rotateX: 0, rotateY: 0, alpha: 1 })
    expect(motion.pose(3).alpha).toBe(0)
    expect(motion.showsSides).toBe(name === 'flow')
  })

  it('uses the plain slide for an unknown name', () => {
    expect(coverStyle('nothing')).toEqual(coverStyle(null))
  })

  it('mirrors poses that were written for one side, and never overshoots them', () => {
    const motion = new CoverMotion(spec({ poses: [pose(1, { x: 0.8, rotateY: 40, scale: 0.7, pivotX: 0 })] }))
    expect(motion.pose(-1)).toMatchObject({ x: -0.8, rotateY: -40, scale: 0.7, pivotX: 1 })
    for (let at = -1; at <= 1; at += 0.05) {
      expect(motion.pose(at).scale).toBeGreaterThanOrEqual(0.7)
      expect(Math.abs(motion.pose(at).x)).toBeLessThanOrEqual(0.8)
    }
    expect(motion.pose(1.25).x).toBeGreaterThan(0.8)
  })

  it('keeps springs within reason and ignores broken poses', () => {
    const motion = new CoverMotion(spec({ stiffness: 1e9, damping: 0, top: 'next', poses: [pose(Number.NaN), pose(0), pose(9)] }))
    expect([motion.stiffness, motion.damping, motion.top]).toEqual([2000, 0.3, 'next'])
    expect(motion.height(1)).toBeGreaterThan(motion.height(0))
    expect(new CoverMotion(spec()).height(0)).toBeGreaterThan(new CoverMotion(spec()).height(1))
  })

  it('writes the pose for the page', () => {
    expect(poseToTransform(pose(0.5), 100)).toBe('translate(50px, 0px) rotate(0deg) scale(1)')
    expect(poseToTransform(pose(1, { rotateY: 30 }), 100)).toContain('perspective(330px) rotateX(0deg) rotateY(30deg)')
  })

  it('arrives also when frames are missing', () => {
    const spring = new CoverSpring()
    spring.target = 1
    for (let frame = 0; frame < 40; frame++) spring.advance(0.1)
    expect(spring.value).toBe(1)
    expect(spring.isResting).toBe(true)
  })
})

describe('cover deck', () => {
  const motion = new CoverMotion(spec({ style: 'slide' }))
  const none = { previous: '', next: '' }
  const keys = (deck: CoverDeck) => deck.shown(none).map(({ key }) => key)

  it('moves the old cover out and the new one in', () => {
    const deck = new CoverDeck()
    deck.place({ key: 'a', url: 'a.jpg' }, 'neutral', true)
    expect(deck.isMoving).toBe(false)
    deck.place({ key: 'b', url: 'b.jpg' }, 'next', true)
    expect(keys(deck)).toEqual(['a', 'b'])
    deck.advance(0.05, motion)
    const [old, now] = deck.shown(none)
    expect(deck.style(old, motion, 100).transform).toMatch(/^translate\(-/)
    expect(deck.style(now, motion, 100).transform).toMatch(/^translate\(\d/)
    expect(deck.isCurrent(now)).toBe(true)
    while (deck.isMoving) deck.advance(1 / 60, motion)
    expect(keys(deck)).toEqual(['b'])
  })

  it('goes back the other way, and follows quick changes without a jump', () => {
    const deck = new CoverDeck()
    deck.place({ key: 'b', url: 'b' }, 'neutral', true)
    deck.place({ key: 'a', url: 'a' }, 'prev', true)
    expect(keys(deck)).toEqual(['a', 'b'])
    deck.advance(0.03, motion)
    deck.place({ key: 'b', url: 'b' }, 'next', true)
    expect(keys(deck)).toEqual(['a', 'b'])
    deck.place({ key: 'c', url: '' }, 'next', true)
    deck.place({ key: 'c', url: 'late' }, 'neutral', true)
    expect(deck.shown(none).at(-1)).toMatchObject({ key: 'c', url: 'late' })
  })

  it('jumps when animations are off, and shows the neighbours it has', () => {
    const deck = new CoverDeck()
    deck.place({ key: 'a', url: 'a' }, 'neutral', false)
    deck.place({ key: 'b', url: 'b' }, 'next', false)
    expect(deck.isMoving).toBe(false)
    expect(deck.shown({ previous: 'p', next: '' }).map(({ url }) => url)).toEqual(['p', 'b'])
  })
})
