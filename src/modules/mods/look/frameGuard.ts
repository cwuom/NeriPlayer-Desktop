// 盯着模组效果运行时的真实帧间隔。着色器在显卡上跑，没法直接量它自己花了多久，但它一旦画不完，
// 整页的帧回调就会跟着变疏。先降低分辨率，再降到一半帧率，还是明显掉帧就停掉它

export type FrameVerdict = 'running' | 'smooth' | 'slow' | 'stop'

const WINDOW_MS = 1500
/** 60 Hz 下两帧是 33 毫秒，留一点误差 */
const SLOW_MS = 28
/**
 * 笔记本省电时整个网页只有 30 帧，不能怪模组，所以只降一降，不停掉。
 * 比 24 帧还慢才算真的画不动
 */
const HEAVY_MS = 42
/** 切后台、合上盖子再回来的第一个间隔可能有几个小时，不能让它一下子占满一整段 */
const LONGEST_MS = 500

export class ModFrameGuard {
  private previous = 0
  private spent = 0
  private slow = 0
  private heavy = 0
  private heavyWindows = 0

  /** 连续超过 `patience` 段时间都画不动才停。`floorMs` 是应用自己限的帧间隔，没有限制时是 0 */
  constructor(private readonly patience: number, private readonly floorMs = 0) {}

  /** 停表以后再动起来时调用，中间的空当不算 */
  rest(): void {
    this.previous = 0
  }

  onFrame(nowMs: number): FrameVerdict {
    const gap = this.previous ? Math.min(nowMs - this.previous, LONGEST_MS) : 0
    this.previous = nowMs
    this.spent += gap
    if (gap > this.limit(SLOW_MS)) this.slow += gap
    if (gap > this.limit(HEAVY_MS)) this.heavy += gap
    return this.spent < WINDOW_MS ? 'running' : this.judge()
  }

  private limit(ms: number): number {
    return this.floorMs ? Math.max(ms, this.floorMs * 1.7) : ms
  }

  private judge(): FrameVerdict {
    const isSlow = this.slow * 2 > this.spent
    this.heavyWindows = this.heavy * 2 > this.spent ? this.heavyWindows + 1 : 0
    this.spent = this.slow = this.heavy = 0
    if (this.heavyWindows > this.patience) return 'stop'
    return isSlow ? 'slow' : 'smooth'
  }
}
