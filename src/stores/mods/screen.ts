// 模组的页面、弹窗、提示条和权限询问。每一种在 screen/ 里各有一个文件，这里只把它们接到后端转来的请求上
import { registerModOperations } from '@/modules/mods/host'
import { dialogOperations } from './screen/dialogs'
import { navigationOperations } from './screen/navigation'
import { noticeOperations } from './screen/notices'
import { closeKeptPages, pageOperations } from './screen/pages'
import { placeOperations } from './places'

export { modNavigation, type ModNavigation } from './screen/navigation'

/** 主窗口打开时调用一次，返回的函数用来收走 */
export function installModScreen(): () => void {
  const stop = registerModOperations({
    ...pageOperations, ...navigationOperations, ...dialogOperations, ...noticeOperations, ...placeOperations,
  })
  return () => {
    stop()
    closeKeptPages()
  }
}
