// 自带的几种换封面样式，和模组自己写的走同一条路。大多只写右边，左边是镜像
import type { ModCoverPose } from '../types'

export type CoverTop = 'near' | 'previous' | 'next'

export const coverPose = (at: number, over: Partial<ModCoverPose> = {}): ModCoverPose => ({
  at, x: 0, y: 0, scale: 1, rotate: 0, rotateX: 0, rotateY: 0, alpha: 1, pivotX: 0.5, pivotY: 0.5, ...over,
})

interface CoverStyle { poses: ModCoverPose[], top: CoverTop }
const style = (top: CoverTop, ...poses: ModCoverPose[]): CoverStyle => ({ poses, top })

/** 并排平移，走远了淡出 */
const SLIDE = style('near', coverPose(0.7, { x: 0.84, scale: 0.95, alpha: 0.92 }), coverPose(1, { x: 1.2, scale: 0.92, alpha: 0 }))

const STYLES: Record<string, CoverStyle | undefined> = {
  slide: SLIDE,
  /** 像把一张卡片拨出去，带一点弧线和旋转 */
  cards: style('near',
    coverPose(0.65, { x: 0.8, y: 0.035, scale: 0.97, rotate: 5, alpha: 0.95 }),
    coverPose(1, { x: 1.24, y: 0.09, scale: 0.94, rotate: 9, alpha: 0 })),
  /** 后一首压在下面，上面那张拿开以后浮上来 */
  stack: style('previous',
    coverPose(-1, { x: -1.3, rotate: -11, alpha: 0 }), coverPose(-0.75, { x: -0.98, rotate: -8 }),
    coverPose(0.9, { scale: 0.86 }), coverPose(1, { scale: 0.84, alpha: 0 })),
  /** 立方体的两个面 */
  cube: style('near',
    coverPose(0.96, { x: 0.96, rotateY: 86.4, pivotX: 0 }), coverPose(1, { x: 1, rotateY: 90, alpha: 0, pivotX: 0 })),
  /** 翻到背面，背面是另一首 */
  flip: style('near',
    coverPose(0.5, { scale: 0.9, rotateY: 90 }), coverPose(0.502, { scale: 0.9, rotateY: 90.36, alpha: 0 }),
    coverPose(1, { rotateY: 180, alpha: 0 })),
  /** 前后两首侧着立在旁边，停下来也看得见 */
  flow: style('near',
    coverPose(1, { x: 0.74, scale: 0.8, rotateY: -46, alpha: 0.72 }), coverPose(2, { x: 1.24, scale: 0.7, rotateY: -52, alpha: 0 })),
  /** 前一首放大着散开，后一首从里面长出来 */
  zoom: style('previous',
    coverPose(-1, { scale: 1.28, alpha: 0 }), coverPose(0.9, { scale: 0.75, alpha: 0.3 }), coverPose(1, { scale: 0.72, alpha: 0 })),
  /** 原地淡出。下面那张是实的，中途不会透出背景 */
  fade: style('previous', coverPose(-1, { alpha: 0 }), coverPose(0.97), coverPose(1, { alpha: 0 })),
}

export const coverStyle = (name: string | null): CoverStyle => STYLES[name ?? ''] ?? SLIDE
