// 失败换成用户看得懂的话。模组写的说明只当普通文字填进去
import { modRejectionOf, type ModRejection } from '../api'
import { EXPIRED, toModFailure, type ModFailure } from '../failure'
import { isPermission, permissionLook } from './permissions'

/** 界面文字的键和要填进去的内容，内容本身也可以是一条界面文字 */
export interface ModText { key: string, args?: Array<string | number | ModText> }

type Translate = (key: string, args: unknown[]) => string

export function tellText(t: Translate, { key, args = [] }: ModText): string {
  return t(key, args.map(arg => (typeof arg === 'object' ? tellText(t, arg) : arg)))
}

const PROBLEMS = new Map<string, string>([
  ['missingHeader', 'mods.problem_header'],
  ['missingName', 'mods.problem_name'],
  ['invalidId', 'mods.problem_id'],
  ['unsupportedApi', 'mods.problem_api'],
  ['unknownPermission', 'mods.problem_permission'],
  ['invalidHost', 'mods.problem_host'],
  ['invalidSetting', 'mods.problem_setting'],
  ['invalidUpdateUrl', 'mods.problem_update'],
  ['tooLarge', 'mods.problem_size'],
  ['packageTooLarge', 'mods.problem_pack_size'],
  ['invalidArchive', 'mods.problem_archive'],
  ['missingEntry', 'mods.problem_entry'],
  ['invalidPath', 'mods.problem_path'],
  ['invalidWords', 'mods.problem_words'],
])
/** 文件数和总共多少 MB，和后端 pack.rs 一致 */
const PACKAGE_LIMITS = [512, 32]

export function rejectionText({ problem, detail }: ModRejection): ModText {
  const key = PROBLEMS.get(problem)
  if (!key) return { key: 'mods.load_failed', args: [detail || problem] }
  return { key, args: problem === 'packageTooLarge' ? PACKAGE_LIMITS : [detail] }
}

const DENIED = 'denied:'
const SIGNED_OUT = 'signed-out:'
const STOPPED = 'mod is not running'
const EXPIRED_MESSAGE = 'the sign-in has expired, please sign in again'

const CODES = new Map<string, string>([
  ['timeout', 'mods.failure_timeout'],
  ['account-renewed', 'mods.failure_renewed'],
  ['insecure', 'mods.url_must_be_https'],
  ['denied', 'mods.login_web_not_allowed'],
])
const PLATFORMS = new Map<string, string>([
  ['netease', 'settings.netease_account'],
  ['bilibili', 'settings.bilibili_account'],
  ['youtube', 'settings.youtube_account'],
])

function missingPermission(code: string): ModText | null {
  const id = code.startsWith(DENIED) ? code.slice(DENIED.length) : ''
  return isPermission(id) ? { key: 'mods.missing_permission', args: [{ key: permissionLook(id).title }] } : null
}

function signedOut(code: string): ModText | null {
  const platform = code.startsWith(SIGNED_OUT) ? PLATFORMS.get(code.slice(SIGNED_OUT.length)) : undefined
  return platform ? { key: 'mods.failure_signed_out', args: [{ key: platform }] } : null
}

function codedText(code: string): ModText | null {
  const key = CODES.get(code)
  return key ? { key } : missingPermission(code) ?? signedOut(code)
}

/** 应用自己知道原因的失败，不知道时是 null */
export function knownFailure({ code, message }: ModFailure): ModText | null {
  if (code === EXPIRED) return message === EXPIRED_MESSAGE ? { key: 'mods.failure_expired' } : null
  if (code) return codedText(code)
  return message === STOPPED ? { key: 'mods.failure_stopped' } : null
}

/** `fallback` 在不知道原因时用，里面填原来的说明 */
export function failureText(error: unknown, fallback = 'mods.load_failed'): ModText {
  const rejection = modRejectionOf(error)
  if (rejection) return rejectionText(rejection)
  const failure = toModFailure(error)
  return knownFailure(failure) ?? { key: fallback, args: [failure.message] }
}
