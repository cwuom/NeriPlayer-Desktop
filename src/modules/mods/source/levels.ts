// 一个音源能给的音质。四个通用档位沿用网易云的键，模组自己起的档位带 `mod:` 前缀
import type { ModQualityLevel, ModSourceSpec } from '../types'
import { oneLine } from './text'

export interface CommonQuality { id: 'standard' | 'high' | 'lossless' | 'hires', key: string, lx: string, rank: number }

export const QUALITIES: readonly CommonQuality[] = [
  { id: 'standard', key: 'standard', lx: '128k', rank: 0 },
  { id: 'high', key: 'exhigh', lx: '320k', rank: 1 },
  { id: 'lossless', key: 'lossless', lx: 'flac', rank: 2 },
  { id: 'hires', key: 'hires', lx: 'flac24bit', rank: 3 },
]
const [STANDARD, HIGH, LOSSLESS, HIRES] = QUALITIES
const PREFERENCES: Record<string, CommonQuality> = { standard: STANDARD, higher: HIGH, exhigh: HIGH, '': HIGH, lossless: LOSSLESS }

export const findQuality = (id: unknown): CommonQuality | null => QUALITIES.find(quality => quality.id === id) ?? null
/** 应用设置里的档位归到哪一个通用档位 */
export const preferredQuality = (key: string): CommonQuality => PREFERENCES[key.trim().toLowerCase()] ?? HIRES

/**
 * 一档音质。`id` 原样交给模组，`key` 是应用里用的键，
 * `like` 是最接近的通用档位，用户没有为这个模组单独选过时靠它挑
 */
export interface ModLevel { id: string, key: string, like: CommonQuality, title: string | null, detail: string | null }
export interface ModLevelOption { key: string, title: string | null, detail: string | null }

export const MAX_LEVELS = 16
const MAX_TITLE_CHARS = 40
const MAX_DETAIL_CHARS = 80
const OWN_PREFIX = 'mod:'
const LEVEL_ID = /^[\w.-]{1,40}$/

export const commonLevel = (quality: CommonQuality): ModLevel =>
  ({ id: quality.id, key: quality.key, like: quality, title: null, detail: null })

/** 模组更新以后不见了的自有档位，当作普通的高音质 */
const wantedOf = (key: string): CommonQuality => (key.startsWith(OWN_PREFIX) ? HIGH : preferredQuality(key))

/** `below` 是前一档，模组没有写 like 时就当和它一样 */
const likeOf = (named: ModQualityLevel | undefined, below: CommonQuality | undefined): CommonQuality =>
  findQuality(named?.like) ?? below ?? STANDARD

function readLevel(id: string, named: ModQualityLevel | undefined, below: CommonQuality | undefined): ModLevel | null {
  const title = oneLine(named?.title, MAX_TITLE_CHARS)
  const detail = oneLine(named?.detail, MAX_DETAIL_CHARS)
  const common = findQuality(id)
  if (common) return { id, key: common.key, like: common, title, detail }
  if (!title || !LEVEL_ID.test(id)) return null
  return { id, key: OWN_PREFIX + id, like: likeOf(named, below), title, detail }
}

/** 低的在前。没有声明时是空的 */
export function levelsOf(source: ModSourceSpec | null | undefined): ModLevel[] {
  const named = new Map(source?.levels.map(level => [level.id, level]))
  const levels: ModLevel[] = []
  for (const id of [...new Set(source?.qualities)].slice(0, MAX_LEVELS)) {
    const level = readLevel(id, named.get(id), levels[levels.length - 1]?.like)
    if (level) levels.push(level)
  }
  // 只有通用档位的时候高低是定好的，写反了也没关系
  return levels.every(level => level.id === level.like.id) ? levels.sort((a, b) => a.like.rank - b.like.rank) : levels
}

/** 模组自己起过名字。没有起过的照旧跟着应用的音质设置走，界面上也不多出选项 */
export const hasNamedLevels = (levels: readonly ModLevel[]): boolean => levels.some(level => level.title)

/** `key` 这一档最接近的通用档位 */
export const commonOf = (levels: readonly ModLevel[], key: string): CommonQuality =>
  levels.find(level => level.key === key)?.like ?? wantedOf(key)

/** 同样接近的有好几档时，通用的那一档优先，其次是最省流量的 */
function indexFor(levels: readonly ModLevel[], key: string): number {
  const exact = levels.findIndex(level => level.key === key)
  if (exact >= 0) return exact
  const limit = wantedOf(key).rank
  const best = levels.filter(level => level.like.rank <= limit).sort((a, b) => b.like.rank - a.like.rank)[0]?.like
  if (!best) return 0
  const common = levels.findIndex(level => level.id === best.id)
  return common >= 0 ? common : levels.findIndex(level => level.like === best)
}

/** 从用户想要的档位开始往下排，来源没有声明的跳过；全都更高时用最低的那一档 */
export function levelCandidates(levels: readonly ModLevel[], key: string): ModLevel[] {
  if (!levels.length) return [commonLevel(wantedOf(key))]
  return levels.slice(0, indexFor(levels, key) + 1).reverse()
}

/** 除了 `key` 以外还可能拿到过的档位，先往下排，再往上排。用来找已经缓存好的 */
export function otherLevelKeys(levels: readonly ModLevel[], key: string): string[] {
  const wanted = commonOf(levels, key)
  const known = [...levels, ...QUALITIES.map(commonLevel)].sort((a, b) => a.like.rank - b.like.rank)
  const below = known.filter(level => level.like.rank <= wanted.rank).reverse()
  const above = known.filter(level => level.like.rank > wanted.rank)
  return [...new Set([...below, ...above].map(level => level.key))].filter(other => other !== key)
}

/** `available` 是模组说这首歌有的那些，没说就是全部。正在用的 `current` 总在里面 */
export const levelOptions = (levels: readonly ModLevel[], available: ReadonlySet<string> | null, current: ModLevel): ModLevelOption[] =>
  levels.filter(level => !available || available.has(level.id) || level.id === current.id)
    .map(({ key, title, detail }) => ({ key, title, detail }))
