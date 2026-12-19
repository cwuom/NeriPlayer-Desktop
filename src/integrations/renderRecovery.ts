// 窗口显示着、也收得到点击，页面却不再出帧时，界面会停在旧画面上：路由和状态都变了，
// 屏幕上什么都没变，看起来就是点什么都没反应（#157）。收到点击后确认帧循环还活着，
// 停住了就请后端让 WebView 重新进入可见状态，并留下日志

const STALL_MS = 500
/** 主线程忙完一段长任务时计时器可能先于帧回调执行，再等一小会儿才下结论 */
const CONFIRM_MS = 250

export interface RenderRecoveryOptions {
  recover: () => Promise<unknown>
  warn: (message: string) => void
}

export function installRenderRecovery({ recover, warn }: RenderRecoveryOptions): () => void {
  let stopWatching: (() => void) | null = null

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
    if (stopWatching) return
    watchNextFrame(() => {
      warn(`no frames after a click, page is ${document.visibilityState}; asking the window to resume rendering`)
      recover().catch(error => warn(`could not resume rendering: ${String(error)}`))
      watchNextFrame(() => warn('still no frames after resuming rendering'))
    })
  }

  window.addEventListener('pointerdown', onPointerDown, { capture: true, passive: true })
  return () => {
    window.removeEventListener('pointerdown', onPointerDown, { capture: true })
    stopWatching?.()
  }
}
