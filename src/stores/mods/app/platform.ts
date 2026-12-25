// 模组读写用户登录的内置平台账号。能少做就少做：写入一件一件来，删除每次都要用户点头
import { needFlag, needPlatformId, needText, needTitle, oneOf } from '@/modules/mods/app/input'
import { inParallel } from '@/modules/mods/app/parallel'
import { bestMatch, closestSong, type MatchCandidate } from '@/modules/mods/app/songMatch'
import { ModFailure, toModFailure } from '@/modules/mods/failure'
import type { ModAsk, ModInput, ModOperations } from '@/modules/mods/host'
import { fieldsOf, listOf, numberOf, textOf } from '@/modules/mods/read'
import type { TrackInfo } from '@/types/track'
import { artistTextOf, modSourceOf, publicCover, shareSong, shareSongs } from '../songs'
import { note, pickedSong, pickedSongs } from './context'
import { agreeToRemove } from './consent'
import { COLLECTION_KINDS, type CollectionKind, type OwnPlaylist, type PlatformAccount, type ShelfItem } from './platforms/account'
import { PLATFORMS, platformNamed, signedInTo } from './platforms'

const MAX_QUERY = 200
const MAX_MATCHES = 200
const MAX_CANDIDATES = 200
const MAX_SONGS = 1_000
const MAX_TITLE = 40
const PARALLEL = 3

const accountOf = (input: ModInput): PlatformAccount => signedInTo(needText(input, 'platform'))

// region 只读

/** 平台没有的那几样直接说没有，不给一份空名单 */
function shelfOf<T>(account: PlatformAccount, shelf: Partial<Record<string, T>>, what: string): T {
  const read = shelf[what]
  if (read) return read
  const offered = Object.keys(shelf)
  throw new ModFailure(`${account.id} has no ${what} to list${offered.length ? `, use one of ${offered.join(', ')}` : ''}`)
}

const offersOf = ({ collections, tracks }: PlatformAccount): string[] => [...Object.keys(collections), ...Object.keys(tracks)]

const kindOf = (what: string): CollectionKind => (what === 'albums' ? 'album' : what === 'artists' ? 'artist' : 'playlist')

export const describeShelfItem = (platform: string, kind: CollectionKind, item: ShelfItem) => ({
  platform, kind, id: item.id, title: item.title, creator: item.creator ?? '', songCount: item.songCount ?? null,
  coverUrl: publicCover(item.coverUrl ?? ''), editable: false,
})

/** 一个歌单或者专辑里的歌 */
export async function songsOfCollection(platform: string, kind: CollectionKind, id: string): Promise<TrackInfo[]> {
  const account = signedInTo(platform)
  // 带冒号的不是普通歌单的编号，例如视频合集
  if (kind === 'playlist' && !id.includes(':')) return account.songs(id)
  const read = account.contents[kind]
  if (!read) throw new ModFailure(`the songs of ${kind}s on ${platform} cannot be listed`)
  return read(id)
}

const reading: ModOperations = {
  'platform.list': () => PLATFORMS.map(({ id, name, signedIn }) => ({ id, name: name(), signedIn: signedIn() })),
  'platform.offers': input => offersOf(platformNamed(needText(input, 'platform'))),
  'platform.playlists': async input => (await accountOf(input).playlists())
    .map(({ coverUrl, ...playlist }) => ({ ...playlist, coverUrl: publicCover(coverUrl ?? '') })),
  'platform.songs': async input => shareSongs(await accountOf(input).songs(needText(input, 'id'))),
  'platform.search': async input => shareSongs(await accountOf(input).search(needText(input, 'query').slice(0, MAX_QUERY))),
  'platform.collections': async (input) => {
    const account = accountOf(input)
    const what = needText(input, 'what')
    return (await shelfOf(account, account.collections, what)()).map(item => describeShelfItem(account.id, kindOf(what), item))
  },
  'platform.tracks': async (input) => {
    const account = accountOf(input)
    return shareSongs(await shelfOf(account, account.tracks, needText(input, 'what'))())
  },
  'platform.songsOf': async (input) => {
    const kind = oneOf(needText(input, 'kind'), COLLECTION_KINDS, 'kind')
    return shareSongs(await songsOfCollection(needText(input, 'platform'), kind, needPlatformId(input)))
  },
  'platform.song': async (input) => {
    const song = await accountOf(input).song(needPlatformId(input))
    return song && shareSong(song)
  },
  'platform.lyrics': async (input) => {
    const account = accountOf(input)
    if (!account.lyrics) throw new ModFailure(`${account.id} has no lyrics`)
    return account.lyrics(needPlatformId(input))
  },
}

// endregion
// region 找同一首歌

const candidateOf = ({ title, artist, album, durationMs }: MatchCandidate): MatchCandidate => ({ title, artist, album, durationMs })

async function matchOne(platform: string, song: TrackInfo) {
  // 本来就是这个平台的歌，不用再找，没登录也一样
  if (modSourceOf(song) === platform) return { song: shareSong(song), score: 100, sure: true }
  const found = await bestMatch(candidateOf(song), signedInTo(platform).search)
  return found && { ...found, song: shareSong(found.song) }
}

async function match(input: ModInput, ask: ModAsk) {
  const platform = platformNamed(needText(input, 'platform')).id
  const songs = await pickedSongs(ask, input, MAX_MATCHES)
  const answers = await inParallel(songs, PARALLEL, song => matchOne(platform, song))
  // 一首都没成多半是没登录或者断网。有成的就把没成的写在它自己的位置上，别的歌不用重来
  const failures = answers.filter(answer => 'error' in answer)
  if (failures.length === answers.length) throw failures[0].error
  return answers.map(answer => ('error' in answer
    ? { song: null, score: 0, sure: false, error: toModFailure(answer.error).message }
    : answer.value))
}

function factsOf(value: unknown): MatchCandidate {
  const song = fieldsOf(value)
  const title = textOf(song.title)?.trim()
  if (!title) throw new ModFailure('expected a song with a title')
  return { title, artist: artistTextOf(song), album: textOf(song.album) ?? '', durationMs: Math.max(0, numberOf(song.durationMs) ?? 0) }
}

function closest(input: ModInput, { modId }: ModAsk) {
  const candidates = listOf(input.candidates)
  if (candidates.length > MAX_CANDIDATES) note(modId, `songs.closest compared the first ${MAX_CANDIDATES} of ${candidates.length} candidates`)
  return closestSong(factsOf(input.song), candidates.slice(0, MAX_CANDIDATES).map(factsOf))
}

// endregion
// region 写入

interface Change<T> {
  /** 没做完时写进日志的话 */
  attempt: string
  done: (answer: T) => string
  run: () => Promise<T>
}

let writing: Promise<unknown> = Promise.resolve()

/** 几个模组的写入排成一队。等用户回答的时候不占着位置，所以先问完再调用这里 */
function write<T>({ modId, signal }: ModAsk, platform: string, { attempt, done, run }: Change<T>): Promise<T> {
  const turn = writing.then(async () => {
    if (signal.aborted) throw new ModFailure('cancelled')
    try {
      const answer = await run()
      note(modId, `${platform}: ${done(answer)}`)
      return answer
    } catch (error) {
      note(modId, `${platform}: could not finish, some of it may be done: ${attempt}: ${toModFailure(error).message}`)
      throw error
    }
  })
  writing = turn.catch(() => {})
  return turn
}

const unavailable = (what: string, platform: string) => new ModFailure(`${what} on ${platform} is not available on the desktop app`)

async function ofPlatform(platform: string, songs: TrackInfo[]): Promise<TrackInfo[]> {
  const other = songs.find(song => modSourceOf(song) !== platform)
  if (other) throw new ModFailure(`${other.title} is not a song from ${platform}, look it up with neri.platform.match first`)
  return songs
}

async function add(input: ModInput, ask: ModAsk): Promise<number> {
  const account = accountOf(input)
  const id = needText(input, 'id')
  const songs = await ofPlatform(account.id, await pickedSongs(ask, input, MAX_SONGS))
  if (!account.add) throw unavailable('adding songs to a playlist', account.id)
  return write(ask, account.id, {
    attempt: `add ${songs.length} songs to the playlist ${id}`,
    done: added => `added ${added} of ${songs.length} songs to the playlist ${id}`,
    run: () => account.add!(id, songs),
  })
}

/** 账号里的那几首。有一首不在歌单里就整个不做，不然用户看到的和脚本以为的对不上 */
async function present(account: PlatformAccount, list: OwnPlaylist, wanted: readonly TrackInfo[]): Promise<TrackInfo[]> {
  const ids = new Set(wanted.map(({ id }) => id))
  const found = new Map((await account.songs(list.id)).filter(({ id }) => ids.has(id)).map(song => [song.id, song]))
  const missing = ids.size - found.size
  if (missing > 0) throw new ModFailure(`${missing} of these songs are not in the playlist ${list.title}`)
  return [...found.values()]
}

/** 「我喜欢的音乐」不能当普通歌单删，要一首首取消喜欢。中途被拒绝就停下，前面做完的仍然算数 */
async function unlikeAll(account: PlatformAccount, songs: readonly TrackInfo[]): Promise<number> {
  let done = 0
  for (const song of songs) {
    try {
      await account.setLiked!(song, false)
    } catch (error) {
      if (!done) throw error
      return done
    }
    done++
  }
  return done
}

async function remove(input: ModInput, ask: ModAsk): Promise<number> {
  const account = accountOf(input)
  const id = needText(input, 'id')
  const wanted = await ofPlatform(account.id, await pickedSongs(ask, input, MAX_SONGS))
  const list = (await account.playlists()).find(playlist => playlist.id === id)
  if (!list) throw new ModFailure(`${id} is not one of the user's own playlists`)
  if (!list.liked || !account.setLiked) throw unavailable('removing songs from a playlist', account.id)
  const songs = await present(account, list, wanted)
  await agreeToRemove(ask, account.name(), list.title, songs)
  return write(ask, account.id, {
    attempt: `remove ${songs.length} songs from the playlist ${list.title}`,
    done: removed => `removed ${removed} of ${songs.length} songs from the playlist ${list.title}`,
    run: () => unlikeAll(account, songs),
  })
}

async function songToUnlike(account: PlatformAccount, song: TrackInfo): Promise<TrackInfo> {
  const list = (await account.playlists()).find(({ liked }) => liked)
  if (!list) throw new ModFailure(`${account.id} has no list of liked songs`)
  return (await present(account, list, [song]))[0]
}

async function setLiked(input: ModInput, ask: ModAsk): Promise<null> {
  const account = accountOf(input)
  const liked = needFlag(input, 'liked')
  const [asked] = await ofPlatform(account.id, [await pickedSong(ask, input.song)])
  const change = account.setLiked
  if (!change) throw new ModFailure(`${account.id} has no list of liked songs that can be changed on the desktop app`)
  const song = liked ? asked : await songToUnlike(account, asked)
  if (!liked) await agreeToRemove(ask, account.name(), null, [song])
  const word = liked ? 'like' : 'unlike'
  await write(ask, account.id, { attempt: `${word} ${song.title}`, done: () => `${word}d ${song.title}`, run: () => change(song, liked) })
  return null
}

const changing: ModOperations = {
  'platform.create': (input) => {
    const { id } = accountOf(input)
    needTitle(input, MAX_TITLE, 'a playlist needs a title')
    throw unavailable('creating a playlist', id)
  },
  'platform.add': add,
  'platform.remove': remove,
  'platform.setLiked': setLiked,
}

// endregion

export const platformOperations: ModOperations = { ...reading, 'platform.match': match, 'songs.closest': closest, ...changing }
