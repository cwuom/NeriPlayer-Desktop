/**
 * 换歌时封面怎样过渡
 *
 * 位置以张为单位：0 是停着的样子，1 是后一首，-1 是前一首。切歌就是所有封面一起平移一张，每张按自己的位置查表。
 * 表里的几个点之间用保持单调的三次曲线连起来：匀速的地方仍是匀速，拐弯的地方是圆的，看不出折角
 */
import type { ModCoverMotion, ModCoverPose } from '../types'
import { clamp } from '../read'
import { coverPose, coverStyle, type CoverTop } from './coverStyles'

const STIFFNESS = 380
const DAMPING = 0.88
const MAX_POSES = 16
/** 离开表的边缘半张以后就看不见了 */
const BEYOND = 0.5
const TRACKS = ['x', 'y', 'scale', 'rotate', 'rotateX', 'rotateY', 'alpha'] as const
type Track = typeof TRACKS[number]

const TOPS: readonly CoverTop[] = ['near', 'previous', 'next']
const finite = (value: number | null | undefined): number | null => (typeof value === 'number' && Number.isFinite(value) ? value : null)

const isUsable = (pose: ModCoverPose): boolean => pose.at !== 0 && Math.abs(pose.at) <= 2
  && Object.values(pose).every(value => Number.isFinite(value))

const mirrored = (pose: ModCoverPose): ModCoverPose => ({
  ...pose, at: -pose.at, x: -pose.x, rotate: -pose.rotate, rotateY: -pose.rotateY, pivotX: 1 - pose.pivotX,
})

/** 只写了一边时另一边是它的镜像。中间永远是停着的样子 */
function arranged(poses: readonly ModCoverPose[]): ModCoverPose[] {
  const left = poses.filter(pose => pose.at < 0)
  const right = poses.filter(pose => pose.at > 0)
  const all = [...(left.length ? left : right.map(mirrored)), coverPose(0), ...(right.length ? right : left.map(mirrored))]
  const seen = new Set<number>()
  return all.filter(pose => !seen.has(pose.at) && seen.add(pose.at)).sort((a, b) => a.at - b.at)
}

/** 两边方向相反或者有一边是平的，这个点就是平的；否则取按距离加权的调和平均，曲线不会冲过头 */
function slope(before: number, after: number, left: number, right: number): number {
  if (before * after <= 0) return 0
  const near = 2 * right + left
  const far = right + 2 * left
  return (near + far) / (near / before + far / after)
}

interface Curve { values: number[], slopes: number[] }

function curve(points: readonly ModCoverPose[], track: Track): Curve {
  const values = points.map(point => point[track])
  const widths = points.slice(1).map((point, index) => point.at - points[index].at)
  const rises = widths.map((width, index) => (values[index + 1] - values[index]) / width)
  const slopes = points.map((_, index) => {
    if (index === 0) return rises[0]
    if (index === rises.length) return rises[index - 1]
    return slope(rises[index - 1], rises[index], widths[index - 1], widths[index])
  })
  return { values, slopes }
}

function valueAt({ values, slopes }: Curve, index: number, width: number, t: number): number {
  const rest = 1 - t
  return rest * rest * ((1 + 2 * t) * values[index] + t * slopes[index] * width)
    + t * t * ((1 + 2 * rest) * values[index + 1] - rest * slopes[index + 1] * width)
}

export class CoverMotion {
  readonly always: boolean
  readonly stiffness: number
  readonly damping: number
  readonly top: CoverTop
  private readonly points: ModCoverPose[]
  private readonly curves: Record<Track, Curve>

  constructor(spec: ModCoverMotion) {
    const named = coverStyle(spec.style)
    const own = spec.poses.filter(isUsable).slice(0, MAX_POSES)
    this.always = spec.always
    this.stiffness = clamp(finite(spec.stiffness) ?? STIFFNESS, 40, 2000)
    this.damping = clamp(finite(spec.damping) ?? DAMPING, 0.3, 2)
    this.top = TOPS.find(top => top === spec.top) ?? (own.length ? 'near' : named.top)
    this.points = arranged(own.length ? own : named.poses)
    this.curves = Object.fromEntries(TRACKS.map(track => [track, curve(this.points, track)])) as Record<Track, Curve>
  }

  /** 停下来以后，旁边的封面还看不看得见 */
  get showsSides(): boolean {
    return this.pose(1).alpha > 0.02 || this.pose(-1).alpha > 0.02
  }

  /** 离中间 `at` 张远时的样子 */
  pose(at: number): ModCoverPose {
    const { points } = this
    const inside = clamp(at, points[0].at, points[points.length - 1].at)
    const index = this.segment(inside)
    const width = points[index + 1].at - points[index].at
    const read = (track: Track): number => valueAt(this.curves[track], index, width, (inside - points[index].at) / width)
    // 表外面的封面照原来的方向继续走，同时淡出
    const beyond = at - inside
    // 转轴不能渐变，不然封面会漂。离中间远的那个点说了算，经过 0 时没有旋转，换过去看不出来
    const pivot = points[inside > 0 ? index + 1 : index]
    return {
      at,
      x: read('x') + beyond * this.edgeSlope('x', beyond),
      y: read('y') + beyond * this.edgeSlope('y', beyond),
      scale: read('scale'), rotate: read('rotate'), rotateX: read('rotateX'), rotateY: read('rotateY'),
      alpha: clamp(read('alpha') * (1 - Math.abs(beyond) / BEYOND), 0, 1),
      pivotX: pivot.pivotX, pivotY: pivot.pivotY,
    }
  }

  /** 叠在一起时谁在上面，数大的在上面。`at` 是离中间几张远 */
  height(at: number): number {
    if (this.top === 'near') return Math.round(at) === 0 ? 10 : 5
    return 10 + (this.top === 'next' ? 1 : -1) * Math.round(clamp(at * 2, -8, 8))
  }

  private segment(at: number): number {
    let index = 0
    while (index < this.points.length - 2 && at > this.points[index + 1].at) index++
    return index
  }

  private edgeSlope(track: Track, beyond: number): number {
    const { slopes } = this.curves[track]
    if (beyond === 0) return 0
    return beyond > 0 ? slopes[slopes.length - 1] : slopes[0]
  }
}

/** 相当于从 3.3 个封面宽的地方看过来，和手机上一样深 */
const PERSPECTIVE = 3.3

/** 写成样式。先转、再缩放、最后平移，转轴由 transform-origin 决定 */
export function poseToTransform(pose: ModCoverPose, size: number): string {
  const depth = pose.rotateX || pose.rotateY
    ? ` perspective(${Math.round(size * PERSPECTIVE)}px) rotateX(${pose.rotateX}deg) rotateY(${pose.rotateY}deg)`
    : ''
  return `translate(${pose.x * size}px, ${pose.y * size}px)${depth} rotate(${pose.rotate}deg) scale(${pose.scale})`
}

/** 停在 1e-3 张以内而且几乎不动了，就当作到了 */
const REST_DISTANCE = 1e-3
const REST_SPEED = 0.02
const STEP_SECONDS = 1 / 240

/** 一根弹簧，把现在看着第几张带到目标上 */
export class CoverSpring {
  value = 0
  target = 0
  private speed = 0

  constructor(private stiffness = STIFFNESS, private damping = DAMPING) {}

  tune(motion: CoverMotion): void {
    this.stiffness = motion.stiffness
    this.damping = motion.damping
  }

  get isResting(): boolean {
    return Math.abs(this.target - this.value) < REST_DISTANCE && Math.abs(this.speed) < REST_SPEED
  }

  /** 分成很小的几步来走，帧率低时也不会弹飞 */
  advance(seconds: number): void {
    const friction = 2 * this.damping * Math.sqrt(this.stiffness)
    for (let left = Math.min(seconds, 0.1); left > 1e-9; left -= STEP_SECONDS) {
      const step = Math.min(left, STEP_SECONDS)
      this.speed += ((this.target - this.value) * this.stiffness - this.speed * friction) * step
      this.value += this.speed * step
    }
    if (this.isResting) this.settle()
  }

  settle(): void {
    this.value = this.target
    this.speed = 0
  }
}
