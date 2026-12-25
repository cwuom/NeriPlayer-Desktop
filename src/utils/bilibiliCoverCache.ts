import { isBackendCover, serverCoverDisplayUrl } from './cover/serverCover'

const BILIBILI_IMAGE_DOMAINS = ['hdslb.com', 'biliimg.com'] as const
const PROXIED_COVER_IMAGE_DOMAINS = [
  ...BILIBILI_IMAGE_DOMAINS,
  'y.qq.com',
  'qqmusic.qq.com',
  'y.gtimg.cn',
  'music.126.net',
  'ytimg.com',
  'ggpht.com',
  'googleusercontent.com',
] as const
const DATA_URL_PATTERN = /^data:(image\/(?:avif|gif|jpe?g|png|webp));base64,([a-z0-9+/]+={0,2})$/i

const DEFAULT_MAX_ENTRIES = 200
// JS 字符串按 UTF-16 存储，每字符 2 字节：12M chars ≈ 24MB 堆内存上限
const DEFAULT_MAX_DATA_URL_CHARS = 12 * 1024 * 1024
const DEFAULT_TTL_MS = 60 * 60 * 1000

interface CoverCacheEntry {
  dataUrl: string
  expiresAt: number
}

export interface BilibiliCoverCacheOptions {
  maxEntries?: number
  maxDataUrlChars?: number
  ttlMs?: number
  now?: () => number
}

export interface ResolveBilibiliCoverOptions {
  forceRefresh?: boolean
}

export function normalizeCoverUrlForDisplay(rawUrl: string): string {
  const trimmed = rawUrl.trim()
  if (!trimmed) return ''
  if (trimmed.startsWith('//')) return `https:${trimmed}`
  return trimmed
}

/** macOS 10.15 自带的 WebKit 不认 WebP，封面会全部空白；replaceChildren 与 WebP 都是 Safari 14 加入的 */
const THUMBNAIL_FORMAT = typeof Element === 'undefined' || 'replaceChildren' in Element.prototype ? 'webp' : 'jpg'

/**
 * B 站图床按显示尺寸取缩略图：拼上 @{w}w_{h}h_1c.webp，替换已有的 @ 处理参数并保留 query 与 hash；
 * 其它来源原样返回（对齐 Android buildBiliThumbnailUrl）
 */
export function buildBiliThumbnailUrl(rawUrl: string, width: number, height: number): string {
  const w = Math.round(width)
  const h = Math.round(height)
  if (!rawUrl.trim() || !(w > 0) || !(h > 0)) return rawUrl
  const normalized = normalizeCoverUrlForDisplay(rawUrl)
  let host: string
  try {
    host = new URL(normalized).hostname
  } catch {
    return rawUrl
  }
  if (!isAllowedImageHost(host, BILIBILI_IMAGE_DOMAINS)) return rawUrl
  const suffixStart = normalized.search(/[?#]/)
  const pathEnd = suffixStart >= 0 ? suffixStart : normalized.length
  const path = normalized.slice(0, pathEnd)
  const operationStart = path.lastIndexOf('@')
  const source = operationStart > path.lastIndexOf('/') ? path.slice(0, operationStart) : path
  return `${source}@${w}w_${h}h_1c.${THUMBNAIL_FORMAT}${normalized.slice(pathEnd)}`
}

export function normalizeBilibiliCoverUrl(rawUrl: string): string {
  const normalized = normalizeProxiedCoverUrl(rawUrl)
  if (!normalized) return ''
  const url = new URL(normalized)
  return isAllowedImageHost(url.hostname, BILIBILI_IMAGE_DOMAINS) ? normalized : ''
}

/** 交给后端代取的封面地址；音乐服务器的封面要保留账号标记，也不能把 http 升成 https */
export function normalizeProxiedCoverUrl(rawUrl: string): string {
  const trimmed = normalizeCoverUrlForDisplay(rawUrl)
  return !trimmed || isBackendCover(trimmed) ? trimmed : platformCoverUrl(trimmed)
}

function platformCoverUrl(address: string): string {
  try {
    const url = new URL(address)
    if (url.protocol === 'http:') url.protocol = 'https:'
    if (url.protocol !== 'https:' || url.username || url.password || url.port) return ''
    if (!isAllowedImageHost(url.hostname, PROXIED_COVER_IMAGE_DOMAINS)) return ''

    url.hash = ''
    return url.toString()
  } catch {
    return ''
  }
}

/** <img> 能直接加载的地址：音乐服务器走 neri-cover 协议，其余平台用原图床地址 */
export function coverImageUrl(rawUrl: string): string {
  return isBackendCover(rawUrl)
    ? serverCoverDisplayUrl(rawUrl)
    : normalizeProxiedCoverUrl(rawUrl) || normalizeCoverUrlForDisplay(rawUrl)
}

export function validateBilibiliCoverDataUrl(dataUrl: string): void {
  const match = DATA_URL_PATTERN.exec(dataUrl)
  if (!match || match[2].length === 0 || match[2].length % 4 === 1) {
    throw new Error('Cover response is not a valid image data URL')
  }
}

export class BilibiliCoverCache {
  private readonly cache = new Map<string, CoverCacheEntry>()
  private readonly pending = new Map<string, Promise<string>>()
  private readonly maxEntries: number
  private readonly maxDataUrlChars: number
  private readonly ttlMs: number
  private readonly now: () => number
  private cachedDataUrlChars = 0

  constructor(
    private readonly fetchCover: (url: string, forceRefresh: boolean) => Promise<string>,
    private readonly decodeCover: (dataUrl: string) => Promise<void>,
    options: BilibiliCoverCacheOptions = {},
  ) {
    this.maxEntries = Math.max(1, options.maxEntries ?? DEFAULT_MAX_ENTRIES)
    this.maxDataUrlChars = Math.max(1, options.maxDataUrlChars ?? DEFAULT_MAX_DATA_URL_CHARS)
    this.ttlMs = Math.max(1, options.ttlMs ?? DEFAULT_TTL_MS)
    this.now = options.now ?? Date.now
  }

  async resolve(
    rawUrl: string,
    options: ResolveBilibiliCoverOptions = {},
  ): Promise<string> {
    const key = normalizeProxiedCoverUrl(rawUrl)
    if (!key) throw new Error('Cover URL is invalid')

    if (options.forceRefresh) {
      this.deleteCached(key)
    } else {
      const cached = this.readCached(key)
      if (cached) return cached

      const pending = this.pending.get(key)
      if (pending) return pending
    }

    // 强制刷新会顶替在途请求；被顶替的结果只还给当初的调用方，不写缓存
    const isLatest = () => this.pending.get(key) === request
    const request: Promise<string> = this.fetchCover(key, options.forceRefresh === true)
      .then(async (dataUrl) => {
        validateBilibiliCoverDataUrl(dataUrl)
        await this.decodeCover(dataUrl)
        if (isLatest()) this.writeCached(key, dataUrl)
        return dataUrl
      })
    this.pending.set(key, request)
    const settle = () => { if (isLatest()) this.pending.delete(key) }
    void request.then(settle, settle)
    return request
  }

  peek(rawUrl: string): string {
    const key = normalizeProxiedCoverUrl(rawUrl)
    if (!key) return ''
    return this.readCached(key) ?? ''
  }

  private readCached(key: string): string | null {
    const entry = this.cache.get(key)
    if (!entry) return null
    if (entry.expiresAt <= this.now()) {
      this.deleteCached(key)
      return null
    }

    this.cache.delete(key)
    this.cache.set(key, entry)
    return entry.dataUrl
  }

  private writeCached(key: string, dataUrl: string): void {
    if (dataUrl.length > this.maxDataUrlChars) return

    this.deleteCached(key)
    this.pruneExpired()
    while (
      this.cache.size >= this.maxEntries
      || this.cachedDataUrlChars + dataUrl.length > this.maxDataUrlChars
    ) {
      const oldestKey = this.cache.keys().next().value
      if (typeof oldestKey !== 'string') break
      this.deleteCached(oldestKey)
    }

    this.cache.set(key, {
      dataUrl,
      expiresAt: this.now() + this.ttlMs,
    })
    this.cachedDataUrlChars += dataUrl.length
  }

  private pruneExpired(): void {
    const now = this.now()
    for (const [key, entry] of this.cache) {
      if (entry.expiresAt <= now) this.deleteCached(key)
    }
  }

  private deleteCached(key: string): void {
    const cached = this.cache.get(key)
    if (!cached) return
    this.cachedDataUrlChars -= cached.dataUrl.length
    this.cache.delete(key)
  }

}

function isAllowedImageHost(
  host: string,
  domains: readonly string[],
): boolean {
  const normalizedHost = host.toLowerCase()
  return domains.some(
    domain => normalizedHost === domain || normalizedHost.endsWith(`.${domain}`),
  )
}
