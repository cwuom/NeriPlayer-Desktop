import { watch } from 'vue'

/** 暂停时只兜底：封面取色这类变化不在 changes 里 */
const PAUSED_POLL_MS = 1_000

/**
 * 主窗口隐藏后 rAF 会停，跟着播放时钟走的内容改用定时器；暂停时放慢，变化由 changes 立即触发
 *
 * @param changes 暂停时也要马上反映的内容；播放中不要读逐帧变化的值，否则每帧都会触发
 */
export function pollPlayback(options: {
  isPlaying: () => boolean
  changes: () => unknown
  intervalMs: number
  run: () => void
}): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null
  function schedule() {
    if (timer !== null) clearTimeout(timer)
    timer = setTimeout(tick, options.isPlaying() ? options.intervalMs : PAUSED_POLL_MS)
  }
  function tick() {
    options.run()
    schedule()
  }
  const stopWatch = watch([options.isPlaying, options.changes], tick)
  schedule()
  return () => {
    stopWatch()
    if (timer !== null) clearTimeout(timer)
    timer = null
  }
}
