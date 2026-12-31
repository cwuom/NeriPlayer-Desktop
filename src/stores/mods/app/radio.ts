// 模组音源自己的电台：一直放下去，快放完就再问它要一批。补歌、换号、用户改放别的时怎么停，和私人漫游用的是同一套
import { computed, shallowRef, watch } from 'vue'
import { defineStore } from 'pinia'
import i18n from '@/i18n'
import { callMod, reportToMod } from '@/modules/mods/api'
import { listIn } from '@/modules/mods/app/answers'
import { pickRadioSongs, RADIO_BATCH, RADIO_RECENT } from '@/modules/mods/app/radio'
import { ModFailure } from '@/modules/mods/failure'
import type { ModOperations } from '@/modules/mods/host'
import { modSongRefOf } from '@/modules/mods/songRef'
import type { InstalledMod } from '@/modules/mods/types'
import { RoamingStation, type RoamingFailure, type RoamingPlayerPort, type RoamingState } from '@/modules/netease/roamingStation'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { modAllows, useModsStore } from '../index'
import { describeSong, findSongs, givenSong, readModSongs } from '../songs'
import { askingMod, everySong } from './context'

const log = createLogger('mods')

export interface ModRadioMode {
  /** 模组的编号 */
  id: string
  /** 从这首开始放相近的，为空时由平台自己挑 */
  seed: TrackInfo | null
  /** 脚本打开的，收回播放控制的权限以后也要停 */
  byScript: boolean
}

const signedIn = ({ contributions, accountName, accountExpired }: InstalledMod): boolean =>
  !contributions.source?.login || (accountName !== null && !accountExpired)

const offers = (mod: InstalledMod, method: string): boolean =>
  modAllows(mod, 'source') && !!mod.contributions.source?.methods.includes(method)

/** 从一首歌开始放。不给歌时要平台自己会选歌才行 */
export const canStartRadio = (mod: InstalledMod, seed: TrackInfo | null): boolean =>
  signedIn(mod) && (offers(mod, 'radio') || (!!seed && offers(mod, 'similar')))

/** 平台自己会选歌时告诉它最近放过哪些，不会时从最后一首接着找相似的 */
function questionFor(mod: InstalledMod, seed: TrackInfo | null, recent: readonly TrackInfo[]): { method: string, input: object } {
  if (offers(mod, 'radio')) {
    return { method: 'source.radio', input: { song: seed && describeSong(seed), recent: recent.slice(-RADIO_RECENT).map(describeSong) } }
  }
  const from = recent[recent.length - 1] ?? seed
  if (!from) throw new ModFailure('there is no song to start from')
  return { method: 'source.similar', input: { song: describeSong(from) } }
}

async function nextBatch(mod: InstalledMod, seed: TrackInfo | null, recent: readonly TrackInfo[]): Promise<TrackInfo[]> {
  const { method, input } = questionFor(mod, seed, recent)
  const answer = await callMod(mod.manifest.id, method, input)
  return pickRadioSongs(readModSongs(mod, (listIn(answer, 'items') ?? []).slice(0, RADIO_BATCH)))
}

const FAILURE_TEXTS: Partial<Record<RoamingFailure, string>> = { empty: 'mods.radio_empty', all_disliked: 'mods.radio_all_disliked' }

export const useModRadioStore = defineStore('modRadio', () => {
  const player = usePlayerStore()
  const mods = useModsStore()
  const state = shallowRef<RoamingState<ModRadioMode>>({ mode: null, starting: false })
  let wanted: ModRadioMode | null = null

  /** 停用、退出登录都是 null。重新登录过就算换了账号，名字一样也可能是另一个人 */
  function accountKey({ id, seed, byScript }: ModRadioMode): string | null {
    const mod = mods.find(id)
    if (!mod?.running || !canStartRadio(mod, seed) || (byScript && !modAllows(mod, 'player.control'))) return null
    return `account:${mod.signedInAt}`
  }

  const port = {
    queueIds: () => player.queue.map(track => track.id),
    queueEpoch: () => player.queueEpoch,
    currentId: () => player.currentTrack?.id ?? null,
    remaining: player.remainingInQueue,
    dislikes: { blocks: player.isDisliked, blockedKeys: player.dislikedKeys, settle: (held, used) => player.settleDislikes(held, used) },
    accountKey,
    play: (songs: TrackInfo[]) => player.playAll(songs),
    append: (songs: TrackInfo[], stillWanted: () => boolean) => songs.forEach(song => player.addToQueueEnd(song, stillWanted)),
    turnOffHeartbeat: () => { if (player.heartbeatEnabled) player.setHeartbeatEnabled(false, { restoreQueue: false }) },
  } satisfies RoamingPlayerPort<ModRadioMode>

  function tellFailure(failure: RoamingFailure, error: unknown): void {
    const mod = wanted && mods.find(wanted.id)
    log.warn('mod radio failed:', failure, error)
    if (!mod) return
    if (error) reportToMod(mod.manifest.id, 'e', `radio failed: ${error instanceof Error ? error.message : String(error)}`).catch(() => {})
    const name = mod.contributions.source?.name || mod.manifest.name
    useToastStore().error(i18n.global.t(FAILURE_TEXTS[failure] ?? 'mods.menu_failed', [name]))
  }

  const station = new RoamingStation<ModRadioMode>(port, {
    async fetchBatch({ id, seed }) {
      const mod = mods.find(id)
      if (!mod) return []
      // 刚开始时队列里还是别的歌，和这个电台无关
      const recent = state.value.starting ? [] : player.queue.filter(track => modSongRefOf(track)?.modId === id)
      return nextBatch(mod, seed, recent)
    },
    onState: (next) => { state.value = next },
    onFailure: tellFailure,
  })

  /** 返回 false 说明没有登录、没有权限或者音源不会挑歌，没有开始 */
  function start(mode: ModRadioMode): boolean {
    if (accountKey(mode) === null) return false
    wanted = mode
    void station.start(mode)
    return true
  }

  /** 只停这个模组的，别的音源正在放的不受影响 */
  function stop(modId: string): void {
    if (state.value.mode?.id === modId) station.stop()
  }

  const phaseOf = (modId: string): 'off' | 'starting' | 'playing' => {
    if (state.value.mode?.id !== modId) return 'off'
    return state.value.starting ? 'starting' : 'playing'
  }

  watch(() => state.value.mode && {
    queue: port.queueIds(), epoch: port.queueEpoch(), current: port.currentId(), remaining: port.remaining(), account: accountKey(state.value.mode),
    dislikes: player.dislikeRevision,
  }, () => station.check())
  // 空闲时只看队列有没有整个换掉，局域网主控可能过了时限才换上这批歌
  watch(() => (wanted ? player.queueEpoch : 0), () => station.check())
  watch(() => player.heartbeatEnabled, (enabled) => { if (enabled) station.stop() })

  return { mode: computed(() => state.value.mode), starting: computed(() => state.value.starting), start, stop, phaseOf }
})

export const radioOperations: ModOperations = {
  'player.startRadio': async (input, ask) => {
    const mod = askingMod(ask)
    const { song = null } = input
    const seed = song === null ? null
      : modAllows(mod, 'library.read') ? (await findSongs(mod, [song], everySong))[0] : givenSong(mod, song)
    if (!useModRadioStore().start({ id: ask.modId, seed, byScript: true })) {
      throw new ModFailure(`the source has to be signed in and offer ${seed ? 'radio() or similar()' : 'radio()'}`)
    }
    return null
  },
  'player.stopRadio': (_, { modId }) => {
    useModRadioStore().stop(modId)
    return null
  },
  'player.radio': (_, { modId }) => useModRadioStore().phaseOf(modId),
}
