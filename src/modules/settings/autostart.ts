// 开机自启：开没开以系统里的登记为准（任务管理器、系统设置的登录项里也能关），不进设置快照，也不参与同步；
// 开机拉起时要不要留在托盘是普通设置 autostartToTray
import { invoke } from '@tauri-apps/api/core'

export interface AutostartStatus {
  /** Flatpak 沙箱里写的自启项系统不认，不提供这个开关 */
  supported: boolean
  enabled: boolean
}

export function getAutostartStatus(): Promise<AutostartStatus> {
  return invoke<AutostartStatus>('get_autostart_status')
}

/** 返回改完后系统里实际的登记状态 */
export function setAutostartEnabled(enabled: boolean): Promise<AutostartStatus> {
  return invoke<AutostartStatus>('set_autostart_enabled', { enabled })
}
