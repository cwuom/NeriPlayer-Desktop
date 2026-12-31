/** 一次加进房间的很多首歌：房间放得下哪些、分几条交、按什么先后交（对齐 Android LanQueueBatch 与 LanQueueCapacity） */
import type { ListenTogetherTrack } from '@/stores/listenTogether/protocol'
import type { LanQueueEdit, LanQueueState } from './types'

export type InsertPlacement = 'next' | 'end'

const MAX_QUEUE_SONGS = 2_000
const MAX_QUEUE_BYTES = 2 * 1024 * 1024
/** 每一项除了歌曲本身，还有编号和标点 */
const ENTRY_BYTES = 40
/** 消息里歌曲以外的字段 */
const HEADER_BYTES = 1_024
/** 旧版主控一次只收一首。交得太多，之后的切歌、点歌都要等它们发完，这么多大约三秒 */
const OLDER_HOST_SONGS = 100

const encoder = new TextEncoder()
const byteLength = (value: unknown) => encoder.encode(JSON.stringify(value)).length
const entrySize = (track: ListenTogetherTrack) => byteLength(track) + ENTRY_BYTES

/**
 * 房间的队列有首数和字节两个上限，超出时主控整批拒绝，所以先挑出放得下的。
 * `tracks` 里没有重复的歌，队列里已经有的只是挪动，不占新的位置
 */
export function fittingTracks(queue: LanQueueState, tracks: readonly ListenTogetherTrack[]): ListenTogetherTrack[] {
  const entries = queue.entries ?? []
  // 队列里原来就重复的歌以第一份为准，倒着放进去让它最后写入
  const queued = new Map([...entries].reverse().map(entry => [entry.track.stableKey, entry.track]))
  let places = MAX_QUEUE_SONGS - entries.length
  let editBytes = MAX_QUEUE_BYTES - HEADER_BYTES
  let queueBytes = editBytes - byteLength(queue)
  return tracks.filter(track => {
    const old = queued.get(track.stableKey)
    const size = entrySize(track)
    const growth = size - (old ? entrySize(old) : 0)
    const place = old ? 0 : 1
    // 已经满了的房间里，不多占地方的歌仍然能挪
    if (size > editBytes || growth > Math.max(0, queueBytes) || place > Math.max(0, places)) return false
    editBytes -= size
    queueBytes -= growth
    places -= place
    return true
  })
}

interface Delivery {
  /** 要交出去的歌，按交的先后 */
  tracks: ListenTogetherTrack[]
  placement: InsertPlacement
  /** 交完以后在该在的位置上的歌 */
  placed: ListenTogetherTrack[]
}

/** `row` 里从 0 开始按先后排着的有几首，中间可以夹着别的 */
const inOrder = (row: number[]) => row.reduce((count, index) => index === count ? count + 1 : count, 0)

/** `row` 开头有几首正好是第 0、1、2……首，中间没有夹着别的 */
function inPlace(row: number[]): number {
  const misplaced = row.findIndex((index, place) => index !== place)
  return misplaced < 0 ? row.length : misplaced
}

/** 不用再交的有几首。中间夹着的歌只有会跟着挪走时才能不算，否则它们会抢在前面播放 */
function settledSongs(row: number[], atEnd: boolean): number {
  const ordered = inOrder(row)
  const strangers = row.includes(-1)
  if (atEnd) return strangers ? 0 : ordered
  const exact = inPlace(row)
  const movable = !strangers && (exact >= OLDER_HOST_SONGS || row.length - ordered < OLDER_HOST_SONGS)
  const settled = movable ? ordered : exact
  // 下一首播放时每首都紧跟着正在播放的歌插进去，排好的不够一次的量就从头再交一遍
  return settled >= OLDER_HOST_SONGS ? settled : 0
}

/** 排好的 `settled` 首后面接着交哪几首。夹在中间的一起交，挪到这一次的歌后面去 */
function nextTurn(row: number[], settled: number, count: number): number[] {
  const rest = Array.from({ length: count - settled }, (_, index) => settled + index)
  const strays = new Set(settled ? row.filter(index => index >= settled) : [])
  // 夹着的太多，一次挪不完，按先后几次挪完
  if (strays.size >= OLDER_HOST_SONGS) return rest.slice(0, OLDER_HOST_SONGS)
  const added = new Set(rest.filter(index => !strays.has(index)).slice(0, OLDER_HOST_SONGS - strays.size))
  return rest.filter(index => strays.has(index) || added.has(index))
}

/** 交完以后，从第一首该在的位置起依次是第几首。`moves` 是各个位置上的是不是会被挪走的那一份 */
function rowAfter(row: number[], moves: boolean[], settled: number, turn: number[], appends: boolean): number[] {
  const others = row.filter((index, place) => !moves[place] || !turn.includes(index))
  if (!appends) return [...turn, ...others]
  return settled ? [...others, ...turn] : turn
}

interface Waiting {
  /** `wanted` 里的第几首，不在里面的是 -1 */
  index: number
  /** 是不是队列里的第一份。旧版主控只挪第一份，重复的留在原处 */
  moves: boolean
}

/** 正在播放的歌后面依次是什么 */
function waitingPlaces(queue: LanQueueState, wanted: ListenTogetherTrack[]): Waiting[] {
  const order = new Map(wanted.map((track, index) => [track.stableKey, index]))
  const seen = new Set<string>()
  const entries = (queue.entries ?? []).map(({ id, track: { stableKey } }) => {
    const moves = !seen.has(stableKey)
    seen.add(stableKey)
    return { id, index: order.get(stableKey) ?? -1, moves }
  })
  return entries.slice(entries.findIndex(entry => entry.id === queue.currentId) + 1)
}

/** 不会被挪走、又没排在该在的位置上的那一份，和不相干的歌一样夹在中间：挪不动的，或者排好的歌多出来的 */
function strayCopies(places: Waiting[]): number[] {
  let ordered = 0
  const settled = places.map(({ index }) => index === ordered && ordered++ >= 0)
  return places.map(({ index, moves }, place) => settled[place] || (moves && index >= ordered) ? index : -1)
}

/**
 * 旧版主控这一次收哪几首。超过 `OLDER_HOST_SONGS` 首时同一批歌要加几次，
 * 已经排好的不再动，从它们后面接着加，几次加完和一次加完的先后一样
 */
function oneByOne(queue: LanQueueState, wanted: ListenTogetherTrack[], atEnd: boolean): Delivery {
  const waiting = waitingPlaces(queue, wanted)
  // 加在最后时只看最后那一段，更前面的歌不影响
  const places = atEnd ? waiting.slice(Math.max(0, waiting.map(({ index }) => index).lastIndexOf(0))) : waiting
  const row = strayCopies(places)
  const settled = settledSongs(row, atEnd)
  const appends = atEnd || settled > 0
  // 旧版主控插不到队列中间，排好的歌后面还有别的歌时只能停在这里，硬插会打乱先后
  const blocked = !atEnd && appends && row.includes(-1)
  const turn = blocked ? [] : nextTurn(row, settled, wanted.length)
  return {
    // 每首都插在正在播放的歌后面时，倒着交出去才能保持原来的先后
    tracks: (appends ? turn : [...turn].reverse()).map(index => wanted[index]),
    placement: appends ? 'end' : 'next',
    placed: wanted.slice(0, inPlace(rowAfter(row, places.map(place => place.moves), settled, turn, appends))),
  }
}

export interface QueueInsertion {
  edits: LanQueueEdit[]
  /** 房间收下的歌的标识，正在播放的那首也算 */
  taken: Set<string>
}

/** `requested` 都是房间能共享的歌，先后就是想要的播放顺序 */
export function planInsertion(
  queue: LanQueueState, requested: readonly ListenTogetherTrack[], placement: InsertPlacement,
): QueueInsertion {
  // 正在播放的那首留在原处，不会交出去，所以也不拿来算地方
  const playing = queue.entries?.find(entry => entry.id === queue.currentId)?.track.stableKey
  const distinct = [...new Map(requested.map(track => [track.stableKey, track])).values()]
  const wanted = fittingTracks(queue, distinct.filter(track => track.stableKey !== playing))
  const delivery = queue.acceptsBatch
    ? { tracks: wanted, placement, placed: wanted }
    : oneByOne(queue, wanted, placement === 'end' || !playing)
  const insert = (tracks: ListenTogetherTrack[]): LanQueueEdit => ({ type: 'INSERT', tracks, placement: delivery.placement })

  const taken = new Set(delivery.placed.map(track => track.stableKey))
  if (playing) taken.add(playing)
  if (!delivery.tracks.length) return { edits: [], taken }
  return { edits: queue.acceptsBatch ? [insert(delivery.tracks)] : delivery.tracks.map(track => insert([track])), taken }
}
