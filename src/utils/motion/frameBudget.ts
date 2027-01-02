// 留 2ms 余量吸收 vsync 抖动，否则 30fps 档会被量化成 20fps
const VSYNC_MARGIN_MS = 2

/**
 * 给慢慢变化的画面限一个重画频率：高刷新率的屏幕上，逐帧重画看不出差别，却多花几倍的电和内存。
 * 截止时间是累积的，144Hz 不会被量化成 48fps
 */
export function createFrameBudget() {
  let nextAt = 0
  return {
    isDue: (nowMs: number) => nowMs >= nextAt - VSYNC_MARGIN_MS,
    spend(nowMs: number, intervalMs: number) {
      nextAt = nextAt > 0 && nowMs - nextAt < intervalMs ? nextAt + intervalMs : nowMs + intervalMs
    },
    reset() { nextAt = 0 },
  }
}
