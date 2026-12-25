// 向导入的洛雪脚本要播放地址。
// 脚本背后的服务器时快时慢，某个音质常常问了没有回音。这里不逐个干等：
// 一种问法一秒半没有回音，下一种也开始问，谁先给出能用的就用谁
import { callMod, reportToMod } from '@/modules/mods/api'
import { attemptsFor, type LxAttempt } from '@/modules/mods/lx/attempts'
import { LxMatches } from '@/modules/mods/lx/matches'
import { musicInfo } from '@/modules/mods/lx/musicInfo'
import { homeOf, LX_PLATFORMS, lxSongRefOf, type LxPlatform, type LxSongId } from '@/modules/mods/lx/platforms'
import { firstAnswer } from '@/modules/mods/lx/race'
import { lxTrack, searchLxPlatform } from '@/modules/mods/lx/search'
import { SharedWork } from '@/modules/mods/lx/sharedWork'
import { SlowAttempts } from '@/modules/mods/lx/slowAttempts'
import { modSongCacheKey } from '@/modules/mods/source/cacheKey'
import { commonLevel, type CommonQuality } from '@/modules/mods/source/levels'
import { NoAddress, readStream, type ModStream } from '@/modules/mods/source/stream'
import type { InstalledMod } from '@/modules/mods/types'
import { SourceGone } from '@/modules/playback/mods/modAudio'
import type { TrackInfo } from '@/types/track'
import { modAllows, useModsStore } from './index'
import { describeSong } from './songs'

const PACE = { patienceMs: 1_500, graceMs: 700, parallel: 6 }
/** 和洛雪给脚本的时间一样 */
const ATTEMPT_MS = 20_000
/** 平台自己还没试过时只等几秒，免得脚本慢了反而拖住本来就能放的歌 */
const FIRST_CHANCE_MS = 5_000
const LAST_CHANCE_MS = 30_000
const LINGER_MS = 10_000

const matches = new LxMatches()
const shared = new SharedWork<ModStream>(LINGER_MS)
const slow = new SlowAttempts()

const scripts = (): InstalledMod[] =>
  useModsStore().running.filter(mod => Object.keys(mod.contributions.lxSources).length > 0 && modAllows(mod, 'source'))

/** 平台自己放得了时，只有用户让洛雪音源先来才问 */
const usable = (unavailable: boolean): InstalledMod[] =>
  scripts().filter(mod => unavailable || mod.lxMode === 'always')

export const canReplaceWithLx = (unavailable: boolean): boolean => usable(unavailable).length > 0
export const isLxSong = (track: TrackInfo): boolean => lxSongRefOf(track) !== null

/** 探索页里能搜的平台。没有导入脚本时搜到了也放不了，不显示 */
export function lxPlatforms(): LxPlatform[] {
  const mods = scripts()
  return LX_PLATFORMS.filter(platform => mods.some(mod => mod.contributions.lxSources[platform]))
}

export async function searchLx(platform: LxPlatform, query: string, page: number): Promise<TrackInfo[]> {
  const songs = await searchLxPlatform(platform, query, page)
  return songs.map(song => lxTrack(platform, song)).filter((track): track is TrackInfo => !!track)
}

function question({ mod, platform, quality }: LxAttempt, track: TrackInfo, id: LxSongId): unknown {
  const { title, artist, album, durationMs, coverUrl } = describeSong(track)
  const song = { title, artist, album, durationMs, coverUrl }
  return {
    source: platform,
    action: 'musicUrl',
    info: { type: quality.lx, musicInfo: musicInfo(platform, song, id, mod.contributions.lxSources[platform].qualities) },
  }
}

const identityOf = (track: TrackInfo): string => {
  const { source, id } = describeSong(track)
  return `${source}-${id}`
}

const cacheKeyOf = (platform: LxPlatform, track: TrackInfo, quality: string): string =>
  isLxSong(track) ? modSongCacheKey(track.id, quality) : `mod-lx-${platform}-${identityOf(track)}-${quality}`

async function askOne(attempt: LxAttempt, track: TrackInfo): Promise<ModStream | null> {
  const { mod, platform, quality, key } = attempt
  const id = await matches.idOn(platform, track)
  if (!id) return null
  const started = Date.now()
  try {
    const answer = await callMod(mod.manifest.id, 'lx.request', question(attempt, track, id), { timeoutMs: ATTEMPT_MS })
    slow.answered(key)
    return await readStream(mod, answer, { wanted: commonLevel(quality), cacheKey: got => cacheKeyOf(platform, track, got) })
  } catch (error) {
    slow.gaveUp(key, started)
    const message = error instanceof Error ? error.message : String(error)
    reportToMod(mod.manifest.id, 'w', `${platform} ${quality.lx}: ${message}`).catch(() => {})
    return null
  }
}

function ask(track: TrackInfo, wanted: CommonQuality, attempts: LxAttempt[], timeoutMs: number): Promise<ModStream | null> {
  const known = [...new Set(attempts.map(({ mod }) => mod.sha256))].sort().join(',')
  return shared.await(`${identityOf(track)}|${wanted.id}|${known}`, timeoutMs, signal =>
    firstAnswer(attempts, PACE, attempt => askOne(attempt, track), signal))
}

function attemptsOf(track: TrackInfo, wanted: CommonQuality, mods: InstalledMod[]): LxAttempt[] {
  const home = homeOf(track)
  return home ? attemptsFor(home.platform, wanted, mods, key => slow.isSlow(key)) : []
}

/** 给网易云的歌换音源，没有找到时是 null */
export async function replaceWithLx(track: TrackInfo, wanted: CommonQuality, unavailable: boolean): Promise<ModStream | null> {
  const attempts = attemptsOf(track, wanted, usable(unavailable))
  return attempts.length ? ask(track, wanted, attempts, unavailable ? LAST_CHANCE_MS : FIRST_CHANCE_MS) : null
}

/** 从探索页搜到的 QQ 音乐、酷狗歌曲，只能靠脚本播放 */
export async function resolveLxSong(track: TrackInfo, wanted: CommonQuality): Promise<ModStream> {
  const attempts = attemptsOf(track, wanted, usable(true))
  if (!attempts.length) throw new SourceGone()
  const stream = await ask(track, wanted, attempts, LAST_CHANCE_MS)
  if (!stream) throw new NoAddress(`no address from ${attempts[0].mod.manifest.name}`)
  return stream
}
