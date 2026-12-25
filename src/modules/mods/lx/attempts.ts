import type { InstalledMod } from '../types'
import { QUALITIES, type CommonQuality } from '../source/levels'
import { LX_PLATFORMS, type LxPlatform } from './platforms'

export interface LxAttempt { mod: InstalledMod, platform: LxPlatform, quality: CommonQuality, key: string }

const declaredBy = (mod: InstalledMod, platform: LxPlatform): string[] => mod.contributions.lxSources[platform]?.qualities ?? []

/** 从想要的音质往下排；全都更高时用最低的那一档 */
function qualitiesFor(declared: readonly string[], wanted: CommonQuality): CommonQuality[] {
  const known = QUALITIES.filter(quality => declared.includes(quality.lx))
  const usable = known.filter(quality => quality.rank <= wanted.rank).reverse()
  return usable.length ? usable : known.slice(0, 1)
}

/**
 * 歌曲本来所在的平台优先，编号直接能用。同一个来源里从想要的音质往下排。
 *
 * 有几个来源时交错着排，第一个来源整个没有回音，也不用等它把每种音质都试完
 */
export function attemptsFor(
  home: LxPlatform, wanted: CommonQuality, mods: readonly InstalledMod[], isSlow: (key: string) => boolean,
): LxAttempt[] {
  const platforms = [home, ...LX_PLATFORMS.filter(platform => platform !== home)]
  const routes = platforms.flatMap(platform => mods
    .map(mod => qualitiesFor(declaredBy(mod, platform), wanted)
      .map(quality => ({ mod, platform, quality, key: `${mod.manifest.id} ${platform} ${quality.lx}` })))
    .filter(route => route.length))
  const placed = routes.flatMap((route, index) => route.map((attempt, step) => ({ attempt, turn: index + step })))
  const ordered = placed.sort((a, b) => a.turn - b.turn).map(({ attempt }) => attempt)
  return [...ordered.filter(({ key }) => !isSlow(key)), ...ordered.filter(({ key }) => isSlow(key))]
}
