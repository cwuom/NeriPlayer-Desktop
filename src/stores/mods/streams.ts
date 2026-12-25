// 播放和下载时去问模组要地址：模组自己的歌，以及给内置平台的歌换音源
import { until } from '@/modules/mods/source/until'
import { callMod, reportToMod } from '@/modules/mods/api'
import { EXPIRED, toModFailure } from '@/modules/mods/failure'
import { firstHookAnswer, hasHook } from '@/modules/mods/hooks'
import { fieldsOf, isFields } from '@/modules/mods/read'
import { isModTrack, modSongRefOf } from '@/modules/mods/songRef'
import { readRefusal, signInExpired } from '@/modules/mods/source/answers'
import { modSongCacheKey } from '@/modules/mods/source/cacheKey'
import {
  commonLevel, hasNamedLevels, levelCandidates, levelOptions, levelsOf, otherLevelKeys, preferredQuality,
  type CommonQuality, type ModLevel,
} from '@/modules/mods/source/levels'
import { QualityChoice, readQuality, usualQuality } from '@/modules/mods/source/qualityChoice'
import { steppingDown } from '@/modules/mods/source/stepDown'
import { describeRejected, readStream, rememberGiven, type ModStream } from '@/modules/mods/source/stream'
import type { InstalledMod } from '@/modules/mods/types'
import {
  SourceGone, type ModAudioPort, type ModFailureKind, type ModLimitAnswer, type ModRecovery, type ModUrlRequest,
} from '@/modules/playback/mods/modAudio'
import type { PlaybackLimit } from '@/modules/playback/playbackFailure'
import type { PlaybackAudioInfo, PlaybackSourceSettings } from '@/modules/playback/playbackSource'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { lanTakeover } from '@/stores/player/lanTakeover'
import type { TrackInfo } from '@/types/track'
import { modAllows, useModsStore } from './index'
import { canReplaceWithLx, isLxSong, replaceWithLx, resolveLxSong } from './lx'
import { describeSong, modSourceOf, shareSong } from './songs'

/** 换源一共等这么久，等不到就用平台自己的结果 */
const REPLACE_MS = 30_000
const READY_MS = 10_000
const EXPIRED_MESSAGE = 'the sign-in has expired, please sign in again'

const supports = (mod: InstalledMod, method: string): boolean => !!mod.contributions.source?.methods.includes(method)

/** 刚打开应用就接着放上次的歌时，模组可能还没有准备好 */
const modsReady = (): Promise<void> => {
  const mods = useModsStore()
  return until(() => mods.ready, READY_MS)
}

export function sourceFor(track: TrackInfo, method: string): { mod: InstalledMod, songId: string } | null {
  const ref = modSongRefOf(track)
  const mod = ref && useModsStore().find(ref.modId)
  return mod && modAllows(mod, 'source') && supports(mod, method) ? { mod, songId: ref.songId } : null
}

const modOfTrack = (track: TrackInfo): InstalledMod | null => {
  const ref = modSongRefOf(track)
  return ref && useModsStore().find(ref.modId)
}

const levelsFor = (track: TrackInfo): ModLevel[] => levelsOf(modOfTrack(track)?.contributions.source)

/** 电脑不分流量和无线网，连着网就当作不限流量的 */
const network = (): string | null => (typeof navigator === 'undefined' || navigator.onLine ? 'wifi' : null)

function urlFailure(mod: InstalledMod, error: unknown): unknown {
  const failure = toModFailure(error)
  if (failure.code !== EXPIRED) return failure
  return signInExpired(mod, failure.message === EXPIRED_MESSAGE ? null : failure.message)
}

async function askUrl(mod: InstalledMod, track: TrackInfo, level: ModLevel, request: ModUrlRequest): Promise<ModStream> {
  const modId = mod.manifest.id
  const question = {
    song: describeSong(track), quality: level.id, reason: request.reason, network: network(),
    rejected: describeRejected(modId, request.rejected),
  }
  const answer = await callMod(modId, 'source.url', question).catch(error => { throw urlFailure(mod, error) })
  const refusal = readRefusal(mod, answer)
  if (refusal) throw refusal
  const stream = await readStream(mod, answer, {
    wanted: level, levels: levelsOf(mod.contributions.source), cacheKey: quality => modSongCacheKey(track.id, quality),
  })
  rememberGiven(stream)
  return stream
}

async function resolve(track: TrackInfo, quality: string, request: ModUrlRequest): Promise<ModStream> {
  await modsReady()
  if (isLxSong(track)) return resolveLxSong(track, preferredQuality(quality))
  const source = sourceFor(track, 'url')
  if (!source) throw new SourceGone()
  try {
    return await steppingDown(levelCandidates(levelsFor(track), quality), level => askUrl(source.mod, track, level, request))
  } catch (error) {
    reportToMod(source.mod.manifest.id, 'w', `source.url: ${error instanceof Error ? error.message : String(error)}`).catch(() => {})
    throw error
  }
}

/** 用户在这个模组里单独选过的那一档；没有选过就是最接近应用设置的那一档 */
function qualityFor(track: TrackInfo, general: string, download: boolean): string {
  const levels = levelsFor(track)
  const mod = modOfTrack(track)
  const picked = download ? mod?.downloadQuality : mod?.quality
  const own = picked && hasNamedLevels(levels) ? levels.find(level => level.id === picked) : undefined
  return (own ?? levelCandidates(levels, general)[0]).key
}

/** 播放页上显示的音质名字和能换的档位。没有自己的档位时由界面照通用的翻译 */
export function describeQuality(track: TrackInfo, key: string): Pick<PlaybackAudioInfo, 'sourceName' | 'qualityLabel' | 'qualityOptions'> | null {
  const mod = modOfTrack(track)
  if (!mod) return null
  const levels = levelsOf(mod.contributions.source)
  const level = levels.find(item => item.key === key)
  return {
    sourceName: mod.manifest.name,
    ...(level?.title ? { qualityLabel: level.title } : {}),
    ...(level && hasNamedLevels(levels) ? {
      qualityOptions: levelOptions(levels, null, level).map(({ key: id, title, detail }) => ({ key: id, label: title ?? id, ...(detail ? { detail } : {}) })),
    } : {}),
  }
}

/** 在房间里听的是别人的音源，本机的模组不能抢在前面 */
const followsRoom = (): boolean => {
  const room = useListenTogetherStore()
  return room.isInSession && !room.isController
}

const REPLACEABLE: Record<string, 'any' | 'hook'> = { netease: 'any', bilibili: 'hook', youtube: 'hook', qq: 'hook' }

function canReplace(track: TrackInfo, unavailable: boolean): boolean {
  const hooked = hasHook('playback.resolve')
  if (!hooked && !canReplaceWithLx(unavailable)) return false
  if (!unavailable && followsRoom()) return false
  const kind = REPLACEABLE[modSourceOf(track)]
  return kind === 'any' || kind === 'hook' && hooked
}

const identityOf = (track: TrackInfo): string => {
  const { source, id, partId } = describeSong(track)
  return `${source}-${id}${partId ? `-${partId}` : ''}`
}

function askHooks(track: TrackInfo, wanted: CommonQuality, unavailable: boolean): Promise<ModStream | null> {
  if (!hasHook('playback.resolve')) return Promise.resolve(null)
  const question = { song: shareSong(track), quality: wanted.id, reason: unavailable ? 'unavailable' : 'play' }
  return firstHookAnswer('playback.resolve', question, (mod, answer) => readStream(mod, answer, {
    wanted: commonLevel(wanted), cacheKey: key => `mod-replace-${mod.manifest.id}-${identityOf(track)}-${key}`,
  }))
}

function within<T>(work: Promise<T>, limitMs: number): Promise<T | null> {
  return new Promise((done, fail) => {
    const timer = setTimeout(() => done(null), limitMs)
    work.then(done, fail).finally(() => clearTimeout(timer))
  })
}

async function replacement(track: TrackInfo, settings: PlaybackSourceSettings, unavailable: boolean): Promise<ModStream | null> {
  const source = modSourceOf(track)
  const wanted = usualQuality(source, settings)
  const found = await askHooks(track, wanted, unavailable)
  return found || source !== 'netease' ? found : replaceWithLx(track, wanted, unavailable)
}

/** 会影响取到什么地址的那几项变了，原来取到的就不再算数 */
let seen: readonly InstalledMod[] = []
let stamp = ''
function revision(): string {
  const { mods } = useModsStore()
  if (mods !== seen) {
    seen = mods
    stamp = mods.filter(mod => mod.running)
      .map(mod => [mod.sha256.slice(0, 8), mod.settingsRevision, mod.signedInAt, mod.lxMode, mod.allowed.length].join('.')).join('+')
  }
  return stamp
}

const choice = new QualityChoice()

/** 房间里大家听的要一样，由不得一台机器上的模组 */
const isShared = (): boolean => useListenTogetherStore().isInSession || !!lanTakeover()

/** 模组的歌用的是它自己那一档，不一定是应用设置里的 */
const settingsNow = (track: TrackInfo, settings: PlaybackSourceSettings): PlaybackSourceSettings => (
  isModTrack(track) ? { ...settings, modQuality: settings.modQuality ?? qualityFor(track, settings.neteaseQuality, false) } : settings
)

async function chooseQuality(track: TrackInfo, settings: PlaybackSourceSettings): Promise<void> {
  const still = choice.begin()
  const source = modSourceOf(track)
  // 电脑里的文件和自建服务器上的歌只有一种音质，没有什么可选
  if (!hasHook('playback.quality') || isShared() || source === 'local' || source === 'server') return
  const [now, levels] = [settingsNow(track, settings), levelsFor(track)]
  const question = { song: shareSong(track), quality: usualQuality(source, now, levels).id, network: network() }
  const chosen = await firstHookAnswer('playback.quality', question, (_, answer) => readQuality(isFields(answer) ? answer.quality : answer))
  if (still()) choice.keep(track.id, source, now, chosen, levels)
}

function limited(track: TrackInfo, limit: PlaybackLimit): Promise<ModLimitAnswer | null> {
  if (!hasHook('playback.limited') || isShared()) return Promise.resolve(null)
  const { startMs = null, endMs = null } = limit.preview ?? {}
  const question = {
    song: shareSong(track), kind: limit.kind, preview: limit.kind === 'preview' ? { startMs, endMs } : null,
    reason: limit.reason, message: limit.message,
  }
  return firstHookAnswer('playback.limited', question, (_, answer) => readAction(answer, ['play', 'skip', 'stop'] as const))
}

function recover(track: TrackInfo, reason: ModFailureKind, attempt: number): Promise<ModRecovery | null> {
  if (!hasHook('player.recover') || isShared()) return Promise.resolve(null)
  const question = { song: shareSong(track), reason, attempt }
  return firstHookAnswer('player.recover', question, (_, answer) => readAction(answer, ['retry', 'skip', 'stop'] as const))
}

/** 只有一个内容的回答可以直接给出来，不用包成对象 */
function readAction<T extends string>(answer: unknown, choices: readonly T[]): T {
  const given = isFields(answer) ? fieldsOf(answer).action : answer
  const action = choices.find(item => item === given)
  if (!action) throw new Error(`expected ${choices.map(item => `'${item}'`).join(', ')}`)
  return action
}

export const modAudioPort: ModAudioPort = {
  resolve,
  qualityFor,
  otherQualities: (track, quality) => otherLevelKeys(levelsFor(track), quality),
  describeQuality,
  canReplace,
  replace: (track, settings, unavailable) => within(replacement(track, settings, unavailable), REPLACE_MS),
  revision,
  chooseQuality,
  chosenSettings: (track, settings) => (hasHook('playback.quality') ? choice.apply(track.id, settings, settingsNow(track, settings)) : settings),
  forgetQuality: () => choice.forget(),
  limited,
  recover,
}

