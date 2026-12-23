// 组件更新到一半抛错后，Vue 记录的节点和页面上的对不上，之后每次更新都会接着报错：
// 画面停在旧的样子，点什么都没反应。这种状态只有重新加载页面才能恢复（见 pageReloader.ts）
import type { App } from 'vue'

/** 开发版给的是名字，正式版给的是文档链接，末尾是同一类错误的编号 */
const UPDATE_ERROR = /^component update$|#runtime-15$/
/** 第一次报错可能碰巧没有影响，短时间内又来一次才算界面坏了 */
const REPEAT_WINDOW_MS = 30_000

function describe(error: unknown): string {
  return error instanceof Error ? `${error.message}\n${error.stack ?? ''}` : String(error)
}

export function installBrokenPageRecovery(app: App, { reloadPage, log }: {
  reloadPage: () => void
  log: (message: string) => void
}) {
  let lastBreak = -Infinity
  let recovering = false

  app.config.errorHandler = (error, _instance, info) => {
    log(`vue error (${info}): ${describe(error)}`)
    if (!UPDATE_ERROR.test(info) || recovering) return
    const repeated = Date.now() - lastBreak < REPEAT_WINDOW_MS
    lastBreak = Date.now()
    if (!repeated) return
    recovering = true
    log('the page can no longer update, reloading it')
    reloadPage()
  }
}
