// 界面坏到只能重新加载页面时用。歌由原生端播放，不会中断，新页面会接回播放会话（见 pageReload.ts）

/** 重新加载后很快又坏，说明重新加载解决不了，不再反复刷新 */
const RELOAD_INTERVAL_MS = 60_000
const RETRY_MS = 500
const LAST_RELOAD_KEY = 'neri:broken-page-reload'

export interface PageReloaderOptions {
  /** 有操作要靠页面接着做（导入、上报统计）时先等它做完 */
  isBusy: () => boolean
  log: (message: string) => void
  reload?: () => void
  storage?: Pick<Storage, 'getItem' | 'setItem'>
}

/**
 * 返回的函数请求重新加载。等待期间界面可能自己好了，`stillBroken` 说不必了就不再刷新；
 * 几处都在等时，只要有一处还坏着就刷新
 */
export function createPageReloader({
  isBusy, log, reload = () => window.location.reload(), storage = window.sessionStorage,
}: PageReloaderOptions): (stillBroken?: () => boolean) => void {
  let waiting: Array<() => boolean> = []

  function claimReload(): boolean {
    try {
      if (Date.now() - Number(storage.getItem(LAST_RELOAD_KEY) ?? 0) < RELOAD_INTERVAL_MS) return false
      storage.setItem(LAST_RELOAD_KEY, String(Date.now()))
      return true
    } catch {
      // 记不下时间就防不住反复刷新，宁可不刷新
      return false
    }
  }

  function reloadWhenPossible() {
    // 窗口收着时不动：重新加载会把窗口显示出来
    if (document.hidden || isBusy()) {
      setTimeout(reloadWhenPossible, RETRY_MS)
      return
    }
    // 请求处理完了，之后还能再请求
    const needed = waiting.some(stillBroken => stillBroken())
    waiting = []
    if (!needed) {
      log('the page recovered while waiting to be reloaded, leaving it as it is')
      return
    }
    if (claimReload()) {
      reload()
      return
    }
    log('the page broke again right after a reload, leaving it as it is')
  }

  return (stillBroken = () => true) => {
    waiting.push(stillBroken)
    if (waiting.length === 1) reloadWhenPossible()
  }
}
