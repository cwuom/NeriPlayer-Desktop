// 模组随播放地址说的其他内容：是不是试听、文件多大、为什么不能放。
// 都是模组写的，不可信：文字限长，数字和编号合理才收，按钮只能做它本来就做得到的事
import { fieldsOf, isFields, listOf, numberOf, textOf, type Fields } from '../read'
import type { InstalledMod } from '../types'
import { MAX_LEVELS } from './levels'
import { oneLine } from './text'

/** 写在提示旁边的按钮。`page`、`url` 和 `login` 只有一个有内容 */
export interface ModAction {
  modId: string
  /** 空的时候由界面按要做的事取名 */
  title: string | null
  page?: string
  params?: Fields
  url?: string
  login?: true
}

/** 只有一段试听。时间是在整首歌里的位置，模组没有说时省略 */
export interface ModPreview { startMs?: number, endMs?: number }
export interface ModFileInfo { id: string | null, size: number | null, md5: string | null, expiresInMs: number | null }
export interface ModAudioFormat { codec: string | null, bitrateKbps: number | null, sampleRateHz: number | null, bitDepth: number | null }

/** 模组说这首歌不能放。`reason` 是它自己的说法，应用只认得要登录 */
export class SongRefused extends Error {
  constructor(
    readonly reason: string,
    readonly userMessage: string | null,
    readonly action: ModAction | null,
    readonly tryLower = false,
  ) {
    super(userMessage ?? `refused: ${reason}`)
    this.name = 'SongRefused'
  }
}

const LOGIN = 'login'
const MAX_MESSAGE_CHARS = 300
const MAX_TITLE_CHARS = 40
const MAX_URL_CHARS = 2_000
const MAX_PARAMS_CHARS = 4_000
const MAX_ID_CHARS = 200
const MAX_CODEC_CHARS = 16
const MAX_FILE_BYTES = 8 * 1024 ** 3
const MAX_SONG_MS = 7 * 24 * 60 * 60 * 1000
const MAX_BITRATE_KBPS = 100_000
const MAX_SAMPLE_RATE_HZ = 1_000_000
const MAX_BIT_DEPTH = 64

function within(value: unknown, max: number): number | null {
  const number = numberOf(value)
  return number !== null && number >= 0 && number <= max ? Math.trunc(number) : null
}

const positive = (value: unknown, max: number): number | null => within(value, max) || null
const messageOf = (value: unknown): string | null => textOf(value)?.trim().slice(0, MAX_MESSAGE_CHARS) || null

const signsIn = (mod: InstalledMod): boolean => !!mod.contributions.source?.login && mod.allowed.includes('account')
const hasPage = (mod: InstalledMod, id: string): boolean =>
  mod.allowed.includes('ui.page') && mod.contributions.pages.some(page => page.id === id)

export const loginAction = (mod: InstalledMod): ModAction | null =>
  signsIn(mod) ? { modId: mod.manifest.id, title: null, login: true } : null

export function readPreview(value: unknown): ModPreview | null {
  if (value === true) return {}
  if (!isFields(value)) return null
  const [startMs, endMs] = [within(value.startMs, MAX_SONG_MS), within(value.endMs, MAX_SONG_MS)]
  return { ...(startMs === null ? {} : { startMs }), ...(endMs === null ? {} : { endMs }) }
}

function pageAction(mod: InstalledMod, button: ModAction, page: string, given: unknown): ModAction | null {
  if (!hasPage(mod, page)) return null
  const params = isFields(given) && JSON.stringify(given).length <= MAX_PARAMS_CHARS ? given : undefined
  return { ...button, page, ...(params ? { params } : {}) }
}

const urlAction = (button: ModAction, url: string): ModAction | null =>
  url.length <= MAX_URL_CHARS && /^https?:\/\/[^\s/]+/i.test(url) ? { ...button, url } : null

/** 做不到的按钮不显示 */
export function readAction(mod: InstalledMod, value: unknown): ModAction | null {
  if (!isFields(value)) return null
  const button: ModAction = { modId: mod.manifest.id, title: oneLine(textOf(value.title), MAX_TITLE_CHARS) }
  if (value.login === true) return signsIn(mod) ? { ...button, login: true } : null
  const page = textOf(value.page)
  if (page !== null) return pageAction(mod, button, page, value.params)
  const url = textOf(value.url)
  return url === null ? null : urlAction(button, url)
}

/** 可以只写一句话，也可以带一个按钮 */
export const readNotice = (mod: InstalledMod, value: unknown): { text: string | null, action: ModAction | null } =>
  isFields(value) ? { text: messageOf(value.text), action: readAction(mod, value.action) } : { text: messageOf(value), action: null }

/** 不是拒绝时返回 null。没有写按钮而原因是要登录时，替它配上 */
export function readRefusal(mod: InstalledMod, answer: unknown): SongRefused | null {
  const refused = fieldsOf(answer).refused
  if (!isFields(refused)) return null
  const word = textOf(refused.reason) ?? ''
  const reason = /^[A-Za-z][\w-]{0,31}$/.test(word) ? word : 'unavailable'
  const action = readAction(mod, refused.action) ?? (reason === LOGIN ? loginAction(mod) : null)
  return new SongRefused(reason, messageOf(refused.message), action, refused.tryLower === true)
}

/** 登录失效而且续不上了，`message` 是模组写的说明 */
export const signInExpired = (mod: InstalledMod, message: string | null): SongRefused =>
  new SongRefused(LOGIN, messageOf(message), loginAction(mod))

export function readFile(fields: Fields): ModFileInfo {
  const id = textOf(fields.fileId)
  const md5 = textOf(fields.md5)?.toLowerCase() ?? ''
  return {
    id: id?.trim() && id.length <= MAX_ID_CHARS ? id : null,
    size: within(fields.size, MAX_FILE_BYTES),
    md5: /^[0-9a-f]{32}$/.test(md5) ? md5 : null,
    expiresInMs: positive(fields.expiresInMs, MAX_SONG_MS),
  }
}

export const readFormat = (fields: Fields): ModAudioFormat => ({
  codec: oneLine(textOf(fields.codec), MAX_CODEC_CHARS),
  bitrateKbps: positive(fields.bitrateKbps, MAX_BITRATE_KBPS),
  sampleRateHz: positive(fields.sampleRateHz, MAX_SAMPLE_RATE_HZ),
  bitDepth: positive(fields.bitDepth, MAX_BIT_DEPTH),
})

/** 这首歌有哪几档，没有说时是 null */
export function readAvailable(fields: Fields): ReadonlySet<string> | null {
  const ids = listOf(fields.available).slice(0, MAX_LEVELS).map(textOf).filter((id): id is string => id !== null)
  return ids.length ? new Set(ids) : null
}
