// 和平台账号之间的同步：喜欢的歌和听过的歌。默认都关着
import { effectScope } from 'vue'
import { keepLikes } from './likes'
import { reportPlays } from './plays'

/** 主窗口打开时调用一次，返回的函数用来收走 */
export function installModAccountSync(): () => void {
  const scope = effectScope(true)
  scope.run(() => {
    keepLikes()
    reportPlays()
  })
  return () => scope.stop()
}
