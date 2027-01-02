// 模组命令的封装。和模组来回的内容是 JSON 文字，在这里变成对象，其余地方不用再管
import { invoke } from '@tauri-apps/api/core'
import { toModFailure } from './failure'
import type {
  InstalledMod, LxMode, ModLogLine, ModPreview, ModQrCode, ModQrState, ModSettings, ModSettingValue,
} from './types'

async function run<T>(command: Promise<T>): Promise<T> {
  try {
    return await command
  } catch (error) {
    throw toModFailure(error)
  }
}

const text = (value: unknown): string => JSON.stringify(value) ?? 'null'
const parse = (value: string): unknown => JSON.parse(value) as unknown

export const DEFAULT_CALL_MS = 30_000

export interface ModCallOptions {
  timeoutMs?: number
  /** 界面上有人在等结果。这时缺的权限可以问他，取播放地址、钩子这类后台的事不行 */
  waiting?: boolean
}

export const connectMods = (language: string) => run(invoke<InstalledMod[]>('mod_connect', { language }))
export const listMods = () => run(invoke<InstalledMod[]>('mod_list'))
export const setModLanguage = (language: string) => run(invoke<void>('mod_set_language', { language }))

export async function callMod(modId: string, method: string, input: unknown = null, options: ModCallOptions = {}): Promise<unknown> {
  const { timeoutMs = DEFAULT_CALL_MS, waiting = false } = options
  return parse(await run(invoke<string>('mod_call', { modId, method, input: text(input), timeoutMs, waiting })))
}

/** 用户点了模组的菜单项、按钮，或者它页面里的东西 */
export async function tapMod(modId: string, method: string, input: unknown = null): Promise<unknown> {
  return parse(await run(invoke<string>('mod_tapped', { modId, method, input: text(input) })))
}

/** 通知订阅了的模组，不等它们处理 */
export const emitToMods = (hook: string, value: unknown) => run(invoke<void>('mod_emit', { hook, value: text(value) }))
/** 应用用起来了。后端每次启动只告诉模组一回，多说几遍也没关系 */
export const reportAppStart = () => run(invoke<void>('mod_report_start'))
/** 只告诉一个模组，它没在运行就算了 */
export const tellMod = (modId: string, name: string, value: unknown) =>
  run(invoke<void>('mod_tell', { modId, name, value: text(value) }))
/** 关掉了这个模组开着的窗口或页面，它还没做完的请求一起收走 */
export const abandonMod = (modId: string) => run(invoke<void>('mod_abandon', { modId }))
export const setBusyMods = (modIds: string[]) => run(invoke<void>('mod_set_busy', { modIds }))
export const reportToMod = (modId: string, level: 'i' | 'w' | 'e', message: string) =>
  run(invoke<void>('mod_report', { modId, level, message }))

export const answerMod = (id: number, value: unknown) => run(invoke<void>('mod_answer', { id, value: text(value) }))
export const refuseMod = (id: number, refusal: { message: string, code: string | null }) =>
  run(invoke<void>('mod_answer', { id, refusal }))

/** 只留下模组能访问的地址，写上归它管和要带的请求头。播放、下载时按这个标记走它自己的联网范围 */
export const markModMedia = (modId: string, urls: string[], headers: Record<string, string>) =>
  run(invoke<string[]>('mod_mark_media', { modId, urls, headers }))

/** 在系统浏览器里打开 http 或 https 网页。先把完整地址给用户看，他同意了才能调用 */
export const openModPage = (url: string) => run(invoke<void>('mod_open_page', { url }))

export type ModOrigin = { type: 'path' | 'url' | 'text', value: string }

/** 清单写错时抛出的说明里带着是哪一种 */
export interface ModRejection { problem: string, detail: string }

export function modRejectionOf(error: unknown): ModRejection | null {
  const value = error as Partial<ModRejection> | null
  return typeof value?.problem === 'string' ? { problem: value.problem, detail: String(value.detail ?? '') } : null
}

/** 失败时原样抛出，由 `modRejectionOf` 或 `toModFailure` 读 */
export const inspectMod = (origin: ModOrigin) => invoke<ModPreview>('mod_inspect', { origin })
export const discardMod = () => run(invoke<void>('mod_discard'))
export const installMod = (sha256: string, granted: string[]) => run(invoke<InstalledMod>('mod_install', { sha256, granted }))
export const uninstallMod = (modId: string) => run(invoke<void>('mod_uninstall', { modId }))
export const exportNameOfMod = (modId: string) => run(invoke<string>('mod_export_name', { modId }))
export const exportMod = (modId: string, path: string) => run(invoke<void>('mod_export', { modId, path }))
export const sourceOfMod = (modId: string) => run(invoke<string>('mod_source', { modId }))

export const setModEnabled = (modId: string, enabled: boolean) => run(invoke<void>('mod_set_enabled', { modId, enabled }))
export const disableAllMods = () => run(invoke<void>('mod_disable_all'))
export const setModGranted = (modId: string, permission: string, granted: boolean) =>
  run(invoke<void>('mod_set_granted', { modId, permission, granted }))
export const askModAgain = (modId: string, key: string) => run(invoke<void>('mod_ask_again', { modId, key }))
export const setLxMode = (mode: LxMode) => run(invoke<void>('mod_set_lx_mode', { mode }))
export const setModQuality = (modId: string, download: boolean, level: string | null) =>
  run(invoke<void>('mod_set_quality', { modId, download, level }))
/** 收藏（`likes`）和播放记录（`plays`）要不要告诉这个平台 */
export const setModSynced = (modId: string, sync: string, on: boolean) => run(invoke<void>('mod_set_synced', { modId, sync, on }))
/** 收藏同步到哪里了，内容只有界面看得懂 */
export const readModLikes = (modId: string) => run(invoke<string | null>('mod_likes', { modId }))
export const keepModLikes = (modId: string, book: string) => run(invoke<void>('mod_keep_likes', { modId, book }))
export const chooseModHome = (modId: string | null) => run(invoke<void>('mod_choose_home', { modId }))
export const modHaltsSeen = () => run(invoke<void>('mod_halts_seen'))

export async function modSettings(modId: string): Promise<ModSettings> {
  return parse(await run(invoke<string>('mod_settings', { modId }))) as ModSettings
}

export const setModSetting = (modId: string, key: string, value: ModSettingValue) =>
  run(invoke<void>('mod_set_setting', { modId, key, value: text(value) }))
export const pressModSetting = (modId: string, key: string) => run(invoke<void>('mod_press_setting', { modId, key }))
export const modStorageSize = (modId: string) => run(invoke<number>('mod_storage_size', { modId }))
export const clearModStorage = (modId: string) => run(invoke<void>('mod_clear_storage', { modId }))
export const modLogs = (modId: string) => run(invoke<ModLogLine[]>('mod_logs', { modId }))
export const clearModLogs = (modId: string) => run(invoke<void>('mod_clear_logs', { modId }))

/** `serverHosts` 是用户在表单里亲手填的服务器，写成 `主机:端口` */
export const loginMod = (modId: string, values: Record<string, string>, serverHosts: string[]) =>
  run(invoke<string>('mod_login', { modId, values, serverHosts }))
export const startModQr = (modId: string) => run(invoke<ModQrCode>('mod_login_qr', { modId }))
export const checkModQr = (modId: string, ticket: unknown) =>
  run(invoke<ModQrState>('mod_login_check', { modId, ticket: text(ticket) }))
/** 打开登录网页一直等到登录好了，用户自己关掉窗口时是 null */
export const loginModOnWeb = (modId: string) => run(invoke<string | null>('mod_login_web', { modId }))
/** 登录页没写登录好了是什么样的，由用户自己说 */
export const confirmModWebLogin = () => run(invoke<void>('mod_login_web_confirm'))
export const logoutMod = (modId: string) => run(invoke<void>('mod_logout', { modId }))
