/**
 * YouTube Music 首页分页（对齐 Android YouTubeMusicHomePaging / appendYouTubeMusicHomeShelves）：
 * 先沿整页 continuation 翻完，再逐个补全带货架续页的货架
 */
import type { HomeFeedItem, HomeFeedShelf } from './youtubeHomeLayout'
import {
  extractYouTubeHomeContinuation, parseYouTubeHomeFeed, parseYouTubeHomeShelfContinuation,
} from './youtubePlaylistParse'

/** 后端实际用的 hl/gl：续页必须沿用首屏那组 */
export interface YoutubeRequestLocale {
  hl: string
  gl: string
}

export interface YoutubeHomeShelfCursor {
  key: string
  title: string
  token: string
  visitedTokens: string[]
}

export interface YoutubeHomeCursor {
  token: string
  locale: YoutubeRequestLocale
  visitedTokens: string[]
  /** 正在补全的货架；为空时 token 是整页续页 */
  activeShelf?: YoutubeHomeShelfCursor
  pendingShelves: YoutubeHomeShelfCursor[]
  nextShelfIndex: number
}

export interface YoutubeHomePage {
  shelves: HomeFeedShelf[]
  next: YoutubeHomeCursor | null
}

function distinctItems(items: HomeFeedItem[]): HomeFeedItem[] {
  const seen = new Set<string>()
  return items.filter((item) => {
    const key = JSON.stringify([item.title, item.browseId ?? '', item.videoId ?? ''])
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

function nextPendingShelf(cursor: YoutubeHomeCursor): YoutubeHomeCursor | null {
  const [shelf, ...rest] = cursor.pendingShelves
  return shelf ? { ...cursor, token: shelf.token, activeShelf: shelf, pendingShelves: rest } : null
}

/** 解析一页响应并算出下一步要请求的游标；首屏传 null */
export function toYoutubeHomePage(data: unknown, locale: YoutubeRequestLocale, cursor: YoutubeHomeCursor | null): YoutubeHomePage {
  const position: YoutubeHomeCursor = cursor
    ? { ...cursor, locale }
    : { token: '', locale, visitedTokens: [], pendingShelves: [], nextShelfIndex: 0 }
  const active = position.activeShelf
  if (active) {
    const page = parseYouTubeHomeShelfContinuation(data)
    const token = page.continuation
    const next = token && !active.visitedTokens.includes(token)
      ? { ...position, token, activeShelf: { ...active, token, visitedTokens: [...active.visitedTokens, token] } }
      : nextPendingShelf(position)
    return { shelves: [{ title: active.title, items: distinctItems(page.items), continuationKey: active.key }], next }
  }

  const pending = [...position.pendingShelves]
  const shelves = parseYouTubeHomeFeed(data).map((parsed, index): HomeFeedShelf => {
    const items = distinctItems(parsed.items)
    if (!parsed.continuation) return { title: parsed.title, items }
    // 同名货架可能不止一个，用出现顺序区分
    const shelf = {
      key: `shelf-${position.nextShelfIndex + index}`, title: parsed.title,
      token: parsed.continuation, visitedTokens: [parsed.continuation],
    }
    pending.push(shelf)
    return { title: parsed.title, items, continuationKey: shelf.key }
  })
  const updated = { ...position, pendingShelves: pending, nextShelfIndex: position.nextShelfIndex + shelves.length }
  const token = extractYouTubeHomeContinuation(data)
  const next = token && !position.visitedTokens.includes(token)
    ? { ...updated, token, visitedTokens: [...position.visitedTokens, token] }
    : nextPendingShelf(updated)
  return { shelves, next }
}

/** 同一个 token 可能先作整页续页、再作某个货架的续页，两者是不同的请求 */
export function youtubeHomeRequestIdentity(cursor: YoutubeHomeCursor): string {
  return JSON.stringify([cursor.activeShelf?.key ?? null, cursor.token])
}

function itemIdentity(item: HomeFeedItem): string {
  return JSON.stringify([item.browseId ?? '', item.videoId ?? ''])
}

/** 续页结果并入已有货架：带续页标识的合并回原货架，其余按标题去掉已出现的条目后追加 */
export function appendYoutubeHomeShelves(current: HomeFeedShelf[], page: HomeFeedShelf[]): HomeFeedShelf[] {
  const result = [...current]
  const keyed = new Map<string, number>()
  current.forEach((shelf, index) => {
    if (shelf.continuationKey) keyed.set(shelf.continuationKey, index)
  })
  const seenByTitle = new Map<string, Set<string>>()
  for (const shelf of page) {
    const key = shelf.continuationKey
    if (!key) {
      let seen = seenByTitle.get(shelf.title)
      if (!seen) {
        seen = new Set(current.filter(item => !item.continuationKey && item.title === shelf.title)
          .flatMap(item => item.items.map(itemIdentity)))
        seenByTitle.set(shelf.title, seen)
      }
      const known = seen
      const fresh = shelf.items.filter((item) => {
        const identity = itemIdentity(item)
        if (known.has(identity)) return false
        known.add(identity)
        return true
      })
      if (fresh.length) result.push({ ...shelf, items: fresh })
      continue
    }
    const position = keyed.get(key)
    if (position === undefined) {
      keyed.set(key, result.length)
      result.push(shelf)
      continue
    }
    const existing = result[position]
    const seen = new Set<string>()
    result[position] = {
      ...existing,
      items: [...existing.items, ...shelf.items].filter((item) => {
        const identity = itemIdentity(item)
        if (seen.has(identity)) return false
        seen.add(identity)
        return true
      }),
    }
  }
  return result
}
