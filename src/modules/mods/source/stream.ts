// 核对模组给出的播放地址
import { markModMedia } from '../api'
import { modMayVisit } from '../network'
import { fieldsOf, isFields, listOf, numberOf, textOf, type Fields } from '../read'
import type { InstalledMod } from '../types'
import {
  readAvailable, readFile, readFormat, readNotice, readPreview,
  type ModAction, type ModAudioFormat, type ModFileInfo, type ModPreview,
} from './answers'
import { commonLevel, findQuality, hasNamedLevels, levelOptions, type ModLevel, type ModLevelOption } from './levels'

export interface ModStream {
  modId: string
  sourceName: string
  /** 写着归哪个模组管的地址，直接交给播放器 */
  urls: string[]
  mimeType: string | null
  /** 0 是模组没有说 */
  durationMs: number
  /** 真正拿到的音质的键 */
  quality: string
  qualityTitle: string | null
  cacheKey: string
  preview: ModPreview | null
  notice: string | null
  action: ModAction | null
  choices: ModLevelOption[]
  file: ModFileInfo
  format: ModAudioFormat
}

/** 模组没有给地址，也没有说为什么。多半是没有这一档音质 */
export class NoAddress extends Error {
  constructor(message = 'no playable url') {
    super(message)
    this.name = 'NoAddress'
  }
}

/** 只给了 m3u8，这里播不了 */
export class PlaylistOnly extends NoAddress {
  constructor() {
    super('playlists are not supported')
    this.name = 'PlaylistOnly'
  }
}

/** 一首歌最多留这么多个地址，前面的都取不到时后面的多半也取不到 */
const MAX_ADDRESSES = 16
const MAX_SONG_MS = 7 * 24 * 60 * 60 * 1000

function requireAllowed(mod: InstalledMod, address: string): void {
  let host: string
  try {
    host = new URL(address).hostname
  } catch {
    throw new Error(`not an http(s) url: ${address.slice(0, 120)}`)
  }
  // `.invalid` 是应用内部地址的保留后缀，请求它会带上用户自己的服务器凭据
  if (/\.invalid\.?$/i.test(host)) throw new Error(`reserved host: ${host}`)
  if (!modMayVisit(mod, address)) throw new Error(`not allowed to reach ${host}`)
}

function addressesOf(fields: Fields): string[] {
  const given = [fields.url, ...listOf(fields.urls)].map(textOf)
    .filter((url): url is string => !!url?.trim()).map(url => url.trim().split('#')[0])
  return [...new Set(given)].slice(0, MAX_ADDRESSES)
}

export const isPlaylist = (address: string, mimeType: string | null): boolean =>
  /mpegurl/i.test(mimeType ?? '') || /\.m3u8$/i.test(address.split('?')[0])

const headersOf = (value: unknown): Record<string, string> => {
  const headers: Record<string, string> = {}
  for (const [name, content] of Object.entries(fieldsOf(value))) {
    const text = textOf(content)
    if (text !== null) headers[name] = text
  }
  return headers
}

/** 地址有一个不在名单里就整个不要，免得模组以为它在用 */
async function marked(mod: InstalledMod, fields: Fields, mimeType: string | null): Promise<string[]> {
  const addresses = addressesOf(fields)
  if (!addresses.length) throw new NoAddress()
  addresses.forEach(address => requireAllowed(mod, address))
  const media = addresses.filter(address => !isPlaylist(address, mimeType))
  if (!media.length) throw new PlaylistOnly()
  const urls = await markModMedia(mod.manifest.id, media, headersOf(fields.headers))
  if (urls.length !== media.length) throw new Error('an address is not on the allowed list')
  return urls
}

function mimeTypeOf(fields: Fields): string | null {
  const mimeType = textOf(fields.mimeType)
  return mimeType && /^(audio|application)\//.test(mimeType) ? mimeType : null
}

function durationOf(fields: Fields): number {
  const duration = numberOf(fields.durationMs) ?? 0
  return duration > 0 && duration <= MAX_SONG_MS ? Math.trunc(duration) : 0
}

/** `levels` 是这个音源自己声明的档位，换源得到的地址只说得出四个通用的 */
function receivedLevel(said: unknown, levels: readonly ModLevel[], wanted: ModLevel): ModLevel {
  const common = findQuality(said)
  return levels.find(level => level.id === said) ?? (common ? commonLevel(common) : wanted)
}

export interface StreamReading {
  wanted: ModLevel
  levels?: readonly ModLevel[]
  /** 按真正拿到的音质存，以后有了更好的才会去取 */
  cacheKey: (qualityKey: string) => string
}

/** `answer` 可以只是一个地址，也可以带着音质、时长这些 */
export async function readStream(mod: InstalledMod, answer: unknown, { wanted, levels = [], cacheKey }: StreamReading): Promise<ModStream> {
  const fields = isFields(answer) ? answer : { url: answer }
  const mimeType = mimeTypeOf(fields)
  const urls = await marked(mod, fields, mimeType)
  const level = receivedLevel(textOf(fields.quality), levels, wanted)
  const notice = readNotice(mod, fields.notice)
  return {
    modId: mod.manifest.id,
    sourceName: mod.manifest.name,
    urls,
    mimeType,
    durationMs: durationOf(fields),
    quality: level.key,
    qualityTitle: level.title,
    cacheKey: cacheKey(level.key),
    preview: readPreview(fields.preview),
    notice: notice.text,
    action: notice.action,
    choices: hasNamedLevels(levels) ? levelOptions(levels, readAvailable(fields), level) : [],
    file: readFile(fields),
    format: readFormat(fields),
  }
}

const MAX_GIVEN = 64
/** 最近给出去的地址。告诉模组哪个地址不能用了的时候，只还给它自己给过的 */
const given = new Map<string, string>()

export function rememberGiven(stream: ModStream): void {
  for (const url of stream.urls.map(address => address.split('#')[0])) {
    given.delete(url)
    given.set(url, stream.modId)
  }
  for (const oldest of given.keys()) {
    if (given.size <= MAX_GIVEN) break
    given.delete(oldest)
  }
}

export interface RejectedUrl { url: string, status: number | null }

export function describeRejected(modId: string, rejected: RejectedUrl | null): RejectedUrl | null {
  const url = rejected?.url.split('#')[0] ?? ''
  return rejected && given.get(url) === modId ? { url, status: rejected.status } : null
}
