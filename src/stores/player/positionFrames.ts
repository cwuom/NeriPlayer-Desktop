/**
 * 播放位置的帧调度：默认逐帧推进；登记过的界面都说得出「下一次变化在哪个位置」时，睡到那一刻再醒。
 *
 * 只剩迷你播放器在显示进度时，画面一秒只变几次（进度条走满一个物理像素、时间跳一秒），
 * 逐帧申请 requestAnimationFrame 却会让 WebKit 每秒走 60 遍完整的渲染流程。
 * 睡醒的时刻由界面自己给出，每个像素仍在原来那一帧出现。
 */

/** 给出当前位置，返回画面下一次会变的位置；说不准时返回当前位置，表示下一帧就要 */
export type NextPositionChange = (positionMs: number) => number

// 后端每 200 ms 报一次位置；睡太久会跟不上缓冲、变速
const POSITION_MAX_SLEEP_MS = 250
// 不到两帧就不值得睡
const POSITION_MIN_SLEEP_MS = 34
// 略早于变化时刻醒来，赶上原本该显示它的那一帧
const POSITION_WAKE_EARLY_MS = 4

// 平滑追赶的时间常数：偏差约按 e^(-t/τ) 收敛
const POSITION_SLEW_TAU_MS = 300
/** 偏差超过该值就逐帧追赶，不睡；更小的偏差在进度条上不到一两个像素 */
export const POSITION_SETTLED_MS = 100
const POSITION_FRAME_MS = 1000 / 60

/**
 * 从上一次显示的位置推进 dt：按自然速度走，同时把与后端预测值的偏差按指数平滑收敛。
 * 落后时略快、超前时略慢（超前太多则停住等后端追上），从不往回拉
 */
export function easePosition(shownMs: number, predictedMs: number, dt: number, speed: number, slept: boolean) {
  // 先扣除自然推进量，避免后台恢复时把同一段经过时间重复算进校正
  const naturalStep = dt * speed
  const error = predictedMs - (shownMs + naturalStep)
  const settled = Math.abs(error) <= POSITION_SETTLED_MS
  // 睡醒时才发现偏差不小，就从这一帧起逐帧追，不能一步补完整段睡眠的量；
  // 更长的间隔是页面在后台停过，一步对齐
  const easeIn = slept && !settled && dt <= POSITION_SLEW_TAU_MS
  const correctionMs = easeIn ? Math.min(dt, POSITION_FRAME_MS) : dt
  const correction = error * Math.min(1, correctionMs / POSITION_SLEW_TAU_MS)
  return { positionMs: shownMs + Math.max(0, naturalStep + correction), settled }
}

export function createPositionFrames() {
  const views = new Set<NextPositionChange>()
  let timer: ReturnType<typeof setTimeout> | null = null
  let sleepingTick: (() => void) | null = null

  function sleeping(): boolean {
    return timer !== null
  }

  function wake(): void {
    if (timer === null) return
    clearTimeout(timer)
    timer = null
    const tick = sleepingTick
    sleepingTick = null
    if (tick) requestAnimationFrame(tick)
  }

  function sleepMs(positionMs: number, speed: number): number {
    if (views.size === 0 || !(speed > 0)) return 0
    let nextMs = Number.POSITIVE_INFINITY
    for (const nextChange of views) nextMs = Math.min(nextMs, nextChange(positionMs))
    const waitMs = Math.min((nextMs - positionMs) / speed - POSITION_WAKE_EARLY_MS, POSITION_MAX_SLEEP_MS)
    return waitMs >= POSITION_MIN_SLEEP_MS ? waitMs : 0
  }

  /** 安排下一次推进：能睡就睡到画面会变之前，否则下一帧 */
  function next(tick: () => void, positionMs: number, speed: number): void {
    const waitMs = sleepMs(positionMs, speed)
    if (waitMs === 0) {
      requestAnimationFrame(tick)
      return
    }
    sleepingTick = tick
    timer = setTimeout(wake, waitMs)
  }

  /**
   * 登记一个显示播放位置的界面，返回注销函数。一个都没登记时逐帧推进，
   * 所以播放页和歌词什么都不用做；会和迷你播放器同时出现、又要逐帧的界面必须登记
   */
  function addView(nextChange: NextPositionChange): () => void {
    views.add(nextChange)
    wake()
    return () => {
      views.delete(nextChange)
      wake()
    }
  }

  return { next, sleeping, wake, addView }
}
