// 关闭主窗口时收进托盘还是退出，以及退出前的落盘
import { invoke } from '@tauri-apps/api/core'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const log = createLogger('close')

/**
 * 关闭主窗口时是否收进托盘。没有托盘可用时关闭必须走退出流程，否则窗口收起后没有图标能找回，
 * 看起来就像应用凭空消失了。每次关闭都现问：Linux 上托盘由桌面面板提供，运行途中会出现也会消失
 */
export async function closeHidesToTray(closeToTray: boolean): Promise<boolean> {
  if (!closeToTray) return false
  // 查询失败按有托盘处理，保持原来的行为
  return invoke<boolean>('tray_available').catch(() => true)
}

/** 与后端 quit.rs 的上限一致：数据库被占住时宁可少存几秒的进度，也不能让用户退不掉 */
const FLUSH_TIMEOUT_MS = 3_000

/** 退出：先落盘再让后端结束进程（托盘「退出」与关闭即退出共用） */
export async function quitApp(flush: () => Promise<unknown>): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined
  const timedOut = new Promise<void>((resolve) => {
    timer = setTimeout(() => {
      log.warn('flush before quit took too long, quitting anyway')
      resolve()
    }, FLUSH_TIMEOUT_MS)
  })
  try {
    await Promise.race([flush(), timedOut])
  } catch (error) {
    log.warn('flush before quit failed:', summarizeLogError(error))
  } finally {
    clearTimeout(timer)
  }
  await invoke('quit_app')
}
