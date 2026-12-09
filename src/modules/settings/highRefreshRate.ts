// Linux 高刷新率：WebKitGTK 默认把界面锁在 60fps，开启后按显示器刷新率绘制。保存在本机配置目录的
// 标记文件里，不进设置快照，也不参与同步：开不开取决于这台电脑的显示器与驱动；重启后生效
import { invoke } from '@tauri-apps/api/core'

export interface HighRefreshStatus {
  /** 只在 Linux 上提供 */
  supported: boolean
  /** 保存的开关，下次启动按它来 */
  saved: boolean
  /** 这次启动是否已生效；与 saved 不同时需要重启 */
  active: boolean
}

export function getHighRefreshStatus(): Promise<HighRefreshStatus> {
  return invoke<HighRefreshStatus>('get_high_refresh_status')
}

/** 保存开关；`restart` 为真时后端立即重启应用使之生效 */
export function setHighRefreshEnabled(enabled: boolean, restart: boolean): Promise<HighRefreshStatus> {
  return invoke<HighRefreshStatus>('set_high_refresh_enabled', { enabled, restart })
}
