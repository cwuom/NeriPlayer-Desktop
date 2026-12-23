// 窗口显示着、也收得到点击，页面却不再出帧时，界面会停在旧画面上：路由和状态都变了，
// 屏幕上什么都没变，看起来就是点什么都没反应（#157）。收到点击后确认帧循环还活着，
// 停住了就请后端让 WebView 重新进入可见状态；停了很久、用户还在点，才重新加载页面

const STALL_MS = 500
/** 主线程忙完一段长任务时计时器可能先于帧回调执行，再等一小会儿才下结论 */
const CONFIRM_MS = 250
/** 机器很忙或用软件渲染时，一帧等上几秒也正常，等这么久都没有才算停死 */
const FROZEN_MS = 10_000
const FROZEN_TICK_MS = 500

export interface RenderRecoveryOptions {
  recover: () => Promise<unknown>
  /** 真正重新加载前会再问一次是不是还停着 */
  reloadPage: (stillBroken: () => boolean) => void
  warn: (message: string) => void
}

export function installRenderRecovery({ recover, reloadPage, warn }: RenderRecoveryOptions): () => void {
  let stopWatching: (() => void) | null = null
  let stopWhenHidden = true
  let frozenMs = 0
  let stopFrozenClock: (() => void) | null = null

  /** 从发现停住算起，直到来了新的一帧。按计时器的次数累计：主线程卡住、系统休眠时它不走，不会算进来 */
  function startFrozenClock() {
    if (stopFrozenClock) return
    frozenMs = 0
    const timer = setInterval(() => {
      if (!document.hidden) frozenMs += FROZEN_TICK_MS
    }, FROZEN_TICK_MS)
    const frame = requestAnimationFrame(() => stopFrozenClock?.())
    stopFrozenClock = () => {
      clearInterval(timer)
      cancelAnimationFrame(frame)
      stopFrozenClock = null
    }
  }

  /** 点击后才转为隐藏（最小化、收进托盘）属于正常暂停，不再等这一帧；卡住的页面不会有这次变化 */
  function onVisibilityChange() {
    if (document.hidden && stopWhenHidden) stopWatching?.()
  }

  function watchNextFrame(onStalled: () => void) {
    let timer = setTimeout(() => {
      timer = setTimeout(() => {
        stopWatching?.()
        onStalled()
      }, CONFIRM_MS)
    }, STALL_MS)
    const frame = requestAnimationFrame(() => stopWatching?.())
    stopWatching = () => {
      clearTimeout(timer)
      cancelAnimationFrame(frame)
      stopWatching = null
    }
  }

  function onPointerDown() {
    if (stopFrozenClock && frozenMs >= FROZEN_MS) {
      warn(`no frames for ${frozenMs / 1000} s although rendering was resumed, reloading the page`)
      frozenMs = 0
      const clock = stopFrozenClock
      reloadPage(() => stopFrozenClock === clock)
      return
    }
    if (stopWatching) return
    stopWhenHidden = true
    watchNextFrame(() => {
      startFrozenClock()
      warn(`no frames after a click, page is ${document.visibilityState}; asking the window to resume rendering`)
      recover().catch(error => warn(`could not resume rendering: ${String(error)}`))
      // 恢复时后端会先隐藏再显示，这次隐藏不能打断复查
      stopWhenHidden = false
      watchNextFrame(() => warn('still no frames after resuming rendering'))
    })
  }

  window.addEventListener('pointerdown', onPointerDown, { capture: true, passive: true })
  document.addEventListener('visibilitychange', onVisibilityChange)
  return () => {
    window.removeEventListener('pointerdown', onPointerDown, { capture: true })
    document.removeEventListener('visibilitychange', onVisibilityChange)
    stopWatching?.()
    stopFrozenClock?.()
  }
}
