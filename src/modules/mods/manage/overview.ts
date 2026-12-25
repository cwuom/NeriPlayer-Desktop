// 管理页要列出来的东西：怎么分组、谁拿着首页、哪些音源有自己的音质
import type { InstalledMod, ModIcon, ModManifest } from '../types'

/** “洛雪音源”这个自带模组，导入的脚本都归它管 */
export const LX_HOST = 'neri.lx'
export const lxScripts = (mods: readonly InstalledMod[]): InstalledMod[] => mods.filter(mod => mod.manifest.kind === 'lx')

/** 用户自己拨的那个开关，总开关关着时它仍然是打开的 */
export const switchedOn = (mod: InstalledMod): boolean => mod.enabled && mod.halt === null

/** 洛雪脚本在“洛雪音源”的页面里管。没有那个模组时照常列出来 */
export function modGroups(mods: readonly InstalledMod[]): { installed: InstalledMod[], bundled: InstalledMod[] } {
  const hosted = mods.some(mod => mod.manifest.id === LX_HOST)
  const listed = mods.filter(mod => !hosted || mod.manifest.kind !== 'lx')
  return { installed: listed.filter(mod => !mod.bundled), bundled: listed.filter(mod => mod.bundled) }
}

export interface HomeTakeover {
  /** 想要首页也得到了许可的 */
  asking: InstalledMod[]
  owner: InstalledMod | null
  /** 整个换掉了，平时的首页设置暂时用不上 */
  replaced: boolean
  /** 只有一个而且正用着时，没有什么可选的 */
  pickable: boolean
  explanation: string
}

const DECLINED = -1

function wantsHome(mod: InstalledMod): boolean {
  const { home, pages } = mod.contributions
  if (!home || !mod.running || !mod.allowed.includes('ui.home')) return false
  const wanted = home.page?.page
  return wanted === undefined || mod.allowed.includes('ui.page') && pages.some(page => page.id === wanted)
}

const turnOf = (mod: InstalledMod): number => (mod.homeTurn > 0 ? mod.homeTurn : Number.MAX_SAFE_INTEGER)

function takeoverText(owner: InstalledMod | null, replaced: boolean): string {
  if (!owner) return 'mods.home_free'
  return replaced ? 'mods.home_replaced' : 'mods.home_arranged'
}

export function homeTakeover(mods: readonly InstalledMod[]): HomeTakeover {
  const asking = mods.filter(wantsHome)
  const queued = asking.filter(mod => mod.homeTurn !== DECLINED).sort((left, right) => turnOf(left) - turnOf(right))
  const owner = queued[0] ?? null
  const replaced = !!owner?.contributions.home?.page
  return { asking, owner, replaced, pickable: !owner || asking.length > 1, explanation: takeoverText(owner, replaced) }
}

export interface QualityLevel {
  id: string
  /** 模组起的名字。通用档位没起名字时是空的，用 `common` 那条界面文字 */
  title: string
  common: string
  detail: string
}

export interface QualityChoice {
  modId: string
  manifest: ModManifest
  name: string
  icon: ModIcon | null
  levels: QualityLevel[]
  /** 空文字表示跟着应用的设置 */
  picked: string
}

const COMMON_LEVELS = new Map<string, string>([
  ['standard', 'settings.q_standard'],
  ['high', 'settings.q_exhigh'],
  ['lossless', 'settings.q_lossless'],
  ['hires', 'settings.q_hires'],
])
const MAX_LEVELS = 16

const oneLine = (text: string | null | undefined, limit: number): string =>
  (text ?? '').replace(/\s*[\r\n]\s*/g, ' ').trim().slice(0, limit)

function levelsOf({ contributions: { source } }: InstalledMod): QualityLevel[] {
  const named = new Map(source?.levels.map(level => [level.id, level]))
  return [...new Set(source?.qualities)].slice(0, MAX_LEVELS).map(id => ({
    id,
    title: oneLine(named.get(id)?.title, 40),
    common: COMMON_LEVELS.get(id) ?? '',
    detail: oneLine(named.get(id)?.detail, 80),
  })).filter(level => level.title || level.common)
}

/** 选过的那一档现在没有了，就当没有选 */
function pickedOf(mod: InstalledMod, levels: readonly QualityLevel[], download: boolean): string {
  const picked = download ? mod.downloadQuality : mod.quality
  return levels.find(level => level.id === picked)?.id ?? ''
}

/** 只有起过自己名字的才列出来，用四个通用档位的一直跟着应用的设置 */
export function qualityChoices(sources: readonly InstalledMod[], download: boolean): QualityChoice[] {
  return sources.flatMap((mod) => {
    const levels = levelsOf(mod)
    if (!levels.some(level => level.title)) return []
    return [{
      modId: mod.manifest.id,
      manifest: mod.manifest,
      name: mod.contributions.source?.name || mod.manifest.name,
      icon: mod.contributions.source?.icon ?? null,
      levels,
      picked: pickedOf(mod, levels, download),
    }]
  })
}

/** 支持登录的音源，账号页里每个占一张卡片 */
export const loginSources = (sources: readonly InstalledMod[]): InstalledMod[] =>
  sources.filter(mod => mod.contributions.source?.login && mod.allowed.includes('account'))

const PACKAGE_FILE = /\.(js|zip)$/i

/** 拖进来的里面第一个能装的。一次只装一个，每个都要单独确认 */
export const droppedMod = (paths: readonly string[]): string | null => paths.find(path => PACKAGE_FILE.test(path)) ?? null
