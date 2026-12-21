// Windows 与 Linux 上界面的渲染方式（是否用显卡加速）。保存在本机的 startup-guard.json，
// 不进设置快照，也不参与同步：一台电脑的显卡驱动有问题，不该把别的设备也切成软件渲染
import { invoke } from '@tauri-apps/api/core'

export type GraphicsMode = 'auto' | 'compatibility'

/** 本次启动所用渲染方式的来源 */
export type GraphicsOrigin = 'default' | 'user' | 'recovery' | 'shiftKey' | 'commandLine' | 'environment'

export type GraphicsNotice = 'recovery' | 'shiftKey'

export interface StartFailure {
  kind: 'unfinishedStart' | 'panic' | 'nativeCrash' | 'webviewProcessFailed'
  detail: string
  atMs: number
  version: string
  graphicsMode: GraphicsMode
}

export interface GraphicsStatus {
  /** Windows 与 Linux 能切换；macOS 的 WKWebView 没有这个选项 */
  supported: boolean
  savedMode: GraphicsMode
  savedOrigin: GraphicsOrigin | null
  activeMode: GraphicsMode
  activeOrigin: GraphicsOrigin
  lastFailure: StartFailure | null
}

export function getGraphicsStatus(): Promise<GraphicsStatus> {
  return invoke<GraphicsStatus>('get_graphics_status')
}

/** 保存渲染方式；`restart` 为真时后端立即重启应用使之生效 */
export function setGraphicsMode(mode: GraphicsMode, restart: boolean): Promise<GraphicsStatus> {
  return invoke<GraphicsStatus>('set_graphics_mode', { mode, restart })
}

/** 自动切换或按住 Shift 启动后要说明一次；读过即清，读失败按没有处理 */
export function takeGraphicsNotice(): Promise<GraphicsNotice | null> {
  return invoke<GraphicsNotice | null>('take_graphics_notice').catch(() => null)
}

/** 这次启动被命令行参数或环境变量指定了渲染方式，设置里的改动要等不带参数启动时才生效 */
export function graphicsModeForcedByLaunch(status: GraphicsStatus): boolean {
  return status.activeOrigin === 'commandLine' || status.activeOrigin === 'environment'
}

/** 保存的渲染方式与正在用的不同，需要重启才生效 */
export function graphicsRestartPending(status: GraphicsStatus): boolean {
  return !graphicsModeForcedByLaunch(status) && status.savedMode !== status.activeMode
}

/** 设置项下方的说明文案键：解释兼容渲染是怎么打开的 */
export function graphicsOriginHintKey(status: GraphicsStatus): string | null {
  if (graphicsModeForcedByLaunch(status)) return 'settings.graphics_compat_forced'
  if (status.activeMode !== 'compatibility') return null
  if (status.activeOrigin === 'recovery') return 'settings.graphics_compat_by_recovery'
  if (status.activeOrigin === 'shiftKey') return 'settings.graphics_compat_by_shift'
  return null
}
