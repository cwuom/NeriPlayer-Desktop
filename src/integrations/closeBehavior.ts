import { invoke } from '@tauri-apps/api/core'

let trayAvailability: Promise<boolean> | null = null

/**
 * 关闭主窗口时是否收进托盘。托盘建不出来时后端只记日志、继续启动，这时关闭必须走退出流程，
 * 否则窗口收起后没有托盘能找回，关闭按钮看起来就像失灵了
 */
export async function closeHidesToTray(closeToTray: boolean): Promise<boolean> {
  if (!closeToTray) return false
  // 托盘只在启动时建一次，结果不会变；查询失败按有托盘处理，保持原来的行为
  trayAvailability ??= invoke<boolean>('tray_available').catch(() => true)
  return trayAvailability
}
