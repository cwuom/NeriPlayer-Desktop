// 组件更新到一半抛错后，Vue 记录的节点和页面上的对不上，之后每次更新都会接着报错：
// 画面停在旧的样子，点什么都没反应。这种状态只有重新加载页面才能恢复；歌由原生端播放，不会中断，
// 新页面会接回播放会话（见 pageReload.ts）
import type { App } from 'vue'

/** 开发版给的是名字，正式版给的是文档链接，末尾是同一类错误的编号 */
const UPDATE_ERROR = /^component update$|#runtime-15$/
/** 第一次报错可能碰巧没有影响，短时间内又来一次才算界面坏了 */
const REPEAT_WINDOW_MS = 30_000
/** 重新加载后很快又坏，说明重新加载解决不了，不再反复刷新 */
const RELOAD_INTERVAL_MS = 60_000
const RETRY_MS = 500
const LAST_RELOAD_KEY = 'neri:broken-page-reload'

export interface BrokenPageRecoveryOptions {
  /** 有操作要靠页面接着做（导入、上报统计）时先等它做完 */
  isBusy: () => boolean
  log: (message: string) => void
  reload?: () => void
  storage?: Pick<Storage, 'getItem' | 'setItem'>
}

function describe(error: unknown): string {
  return error instanceof Error ? `${error.message}\n${error.stack ?? ''}` : String(error)
}

export function installBrokenPageRecovery(app: App, {
  isBusy, log, reload = () => window.location.reload(), storage = window.sessionStorage,
}: BrokenPageRecoveryOptions) {
  let lastBreak = -Infinity
  let recovering = false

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
    if (claimReload()) reload()
    else log('the page broke again right after a reload, leaving it as it is')
  }

  app.config.errorHandler = (error, _instance, info) => {
    log(`vue error (${info}): ${describe(error)}`)
    if (!UPDATE_ERROR.test(info) || recovering) return
    const repeated = Date.now() - lastBreak < REPEAT_WINDOW_MS
    lastBreak = Date.now()
    if (!repeated) return
    recovering = true
    log('the page can no longer update, reloading it')
    reloadWhenPossible()
  }
}
