import { invoke } from '@tauri-apps/api/core'

/**
 * 关闭主窗口时是否收进托盘。没有托盘可用时关闭必须走退出流程，否则窗口收起后没有图标能找回，
 * 看起来就像应用凭空消失了。每次关闭都现问：Linux 上托盘由桌面面板提供，运行途中会出现也会消失
 */
export async function closeHidesToTray(closeToTray: boolean): Promise<boolean> {
  if (!closeToTray) return false
  // 查询失败按有托盘处理，保持原来的行为
  return invoke<boolean>('tray_available').catch(() => true)
}
