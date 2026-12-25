// 收藏一首模组平台的歌时，也在平台的账号里点喜欢，反过来也一样。用户为这个音源打开开关以后才做
import { computed, effectScope, onScopeDispose, watch, type EffectScope } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { callMod, keepModLikes, readModLikes, reportToMod } from '@/modules/mods/api'
import { ModFailure } from '@/modules/mods/failure'
import { knownFailure } from '@/modules/mods/manage/failureText'
import { fieldsOf } from '@/modules/mods/read'
import { modSongRefOf, modTrackId } from '@/modules/mods/songRef'
import { ledgerText, readLedger } from '@/modules/mods/source/likeLedger'
import { LikeSync, LIKES_OFF, NO_FAVORITES, type LikeBook, type LikePlatform, type ModFavorites } from '@/modules/mods/source/likeSync'
import { offers, syncs } from '@/modules/mods/source/syncs'
import type { InstalledMod } from '@/modules/mods/types'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { useLikedSongsStore } from '@/stores/likedSongs'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { pageVisible } from './app/follow'
import { useModsStore } from './index'
import { modText } from './manage'
import { describeSong } from './songs'

const log = createLogger('mods')

const SETTLE_MS = 2_000
const CHECK_MS = 30 * 60 * 1000
const WRITE_MS = 60_000

/** 昵称、服务器都可能和另一个账号一样，所以每次重新登录都从头对起 */
interface Account { modId: string, name: string, asks: boolean }

const accountOf = (mod: InstalledMod): Account => ({
  modId: mod.manifest.id, name: [mod.signedInAt, mod.accountName ?? '', ...mod.serverHosts].join('\n'), asks: offers(mod, 'liked'),
})

function ownSongs(modId: string, tracks: readonly Pick<TrackInfo, 'id'>[]): Map<string, TrackInfo> {
  return new Map(tracks.flatMap((track) => {
    const ref = modSongRefOf(track)
    return ref?.modId === modId ? [[ref.songId, track as TrackInfo] as const] : []
  }))
}

/** 应用平时只留着收藏的编号，这里还要歌名，告诉平台时用得上 */
function favoritesOf(modId: string): ModFavorites<TrackInfo> {
  const liked = useLikedSongsStore()
  let read: { source: unknown, songs: Map<string, TrackInfo> } | null = null
  const change = async (songs: readonly TrackInfo[], wanted: boolean): Promise<void> => {
    for (const song of songs) {
      if (liked.isTrackLiked(song) !== wanted && !await liked.toggleTrack(song)) throw new ModFailure('the favorites could not be changed')
    }
  }
  return {
    async current() {
      if (!liked.isLoaded) await liked.loadLikedPlaylist()
      const [id, source] = [liked.likedPlaylistId, liked.likedTracks]
      // 没有读成时也是空的，当成一首都没有的话，账号里喜欢的歌会全被取消
      if (id === null) return liked.isLoaded ? NO_FAVORITES : null
      if (read?.source === source) return read.songs
      try {
        const tracks = ownSongs(modId, source).size ? await invoke<unknown[]>('get_playlist_tracks', { id }) : []
        read = { source, songs: ownSongs(modId, tracks.map(normalizeTrack)) }
        return read.songs
      } catch (error) {
        log.warn('favorites could not be read:', error)
        return null
      }
    },
    add: songs => change(songs, true),
    remove: songs => change(songs, false),
  }
}

/** 排到这一首的时候用户可能刚关掉开关 */
function present(modId: string): InstalledMod {
  const mod = useModsStore().find(modId)
  if (!mod || !syncs(mod, 'likes')) throw new ModFailure('syncing likes is off', LIKES_OFF)
  return mod
}

function answersIn(answer: unknown): (boolean | null)[] {
  const items = Array.isArray(answer) ? answer : fieldsOf(answer).items
  return Array.isArray(items) ? items.map(item => (typeof item === 'boolean' ? item : null)) : []
}

const note = (modId: string, message: string): void => { reportToMod(modId, 'w', message).catch(() => {}) }

function tell(modId: string, error: ModFailure): void {
  const mod = useModsStore().find(modId)
  if (!mod) return
  note(modId, `like failed: ${error.message}`)
  const name = mod.contributions.source?.name || mod.manifest.name
  const reason = knownFailure(error)
  useToastStore().show(reason ? `${name}: ${modText(reason)}` : modText({ key: 'mods.like_failed', args: [name] }), 'info')
}

const platformOf = (modId: string): LikePlatform<TrackInfo> => ({
  async like(song, liked) {
    present(modId)
    await callMod(modId, 'source.like', { song: describeSong(song), liked }, { timeoutMs: WRITE_MS })
  },
  async liked(songs) {
    present(modId)
    return answersIn(await callMod(modId, 'source.liked', { songs: songs.map(describeSong) }))
  },
  bare: id => ({ id: modTrackId(modId, id) ?? '', title: '', artist: '', album: '', durationMs: 0, coverUrl: '', audioUrl: '' }),
  note: message => note(modId, message),
  tell: error => tell(modId, error),
})

const bookOf = ({ modId, name }: Account): LikeBook => ({
  read: async () => readLedger(await readModLikes(modId), name),
  write: ledger => keepModLikes(modId, ledgerText(ledger)),
})

/** 打开开关、登录和应用启动时核对一次，之后回到前台时隔一阵再核对 */
function follow(account: Account): void {
  const sync = new LikeSync(platformOf(account.modId), favoritesOf(account.modId), bookOf(account))
  const [liked, player, visible] = [useLikedSongsStore(), usePlayerStore(), pageVisible()]
  let turn: Promise<unknown> = Promise.resolve()
  let stopped = false
  let ready = false
  let checkedAt = 0
  const next = (work: () => Promise<unknown>): void => { turn = turn.then(() => (stopped ? undefined : work())).catch(error => note(account.modId, String(error))) }

  function check(): void {
    checkedAt = Date.now()
    next(async () => {
      // 先问清楚平台那边有哪些，已经喜欢了的就不用再送一遍
      if (!account.asks || await sync.check()) await sync.push()
      ready = true
    })
  }

  check()
  watch(visible, shown => { if (shown && Date.now() - checkedAt >= CHECK_MS) check() })
  watch(() => liked.likedTracks, () => { if (ready) next(() => sync.push()) })
  if (account.asks) {
    let settling: ReturnType<typeof setTimeout> | undefined
    watch(() => player.currentTrack?.id, () => {
      clearTimeout(settling)
      const song = player.currentTrack
      const ref = modSongRefOf(song)
      if (!song || ref?.modId !== account.modId) return
      // 连着切歌时只问停下来的那一首
      settling = setTimeout(() => next(() => sync.look(ref.songId, song)), SETTLE_MS)
    }, { immediate: true })
    onScopeDispose(() => clearTimeout(settling))
  }
  onScopeDispose(() => {
    stopped = true
    sync.stop()
  })
}

/** 没有哪个音源打开开关时不读收藏，也不跟播放。集合里的每一项各跑各的，去掉的才停下 */
export function keepLikes(): void {
  const mods = useModsStore()
  const running = new Map<string, EffectScope>()
  const wanted = computed(() => new Map(mods.running.filter(mod => syncs(mod, 'likes')).map(accountOf).map(account => [JSON.stringify(account), account])))
  watch(() => [...wanted.value.keys()].join('\n'), () => {
    for (const [key, scope] of running) {
      if (wanted.value.has(key)) continue
      scope.stop()
      running.delete(key)
    }
    for (const [key, account] of wanted.value) {
      if (running.has(key)) continue
      const scope = effectScope(true)
      running.set(key, scope)
      scope.run(() => follow(account))
    }
  }, { immediate: true })
  onScopeDispose(() => running.forEach(scope => scope.stop()))
}
