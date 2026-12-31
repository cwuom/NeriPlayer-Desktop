import { describe, expect, it } from 'vitest'
import type { ListenTogetherTrack } from '@/stores/listenTogether/protocol'
import { fittingTracks, planInsertion, type InsertPlacement } from '../queueBatch'
import type { LanQueueEdit, LanQueueState } from '../types'

const MAX_BYTES = 2 * 1024 * 1024
const bytes = (value: unknown) => new TextEncoder().encode(JSON.stringify(value)).length
const numbers = (from: number, count: number) => Array.from({ length: count }, (_, index) => from + index)

const song = (id: number, text = ''): ListenTogetherTrack => ({
  stableKey: `netease:${id}`, channelId: 'netease', audioId: `${id}`,
  name: `Song ${id}${text}`, artist: `Artist${text}`, album: `Album${text}`, durationMs: 10_000,
})
const longSong = (id: number) => song(id, 'x'.repeat(490))

const roomOf = (tracks: ListenTogetherTrack[], acceptsBatch = true): LanQueueState => ({
  revision: 1,
  entries: tracks.map((track, index) => ({ id: index.toString(36), track })),
  currentId: tracks.length ? '0' : undefined,
  ...(acceptsBatch && { acceptsBatch }),
})
const olderRoom = (ids: number[]) => roomOf(ids.map(id => song(id)), false)
const ids = (tracks: readonly ListenTogetherTrack[]) => tracks.map(track => Number(track.audioId))
const sentIds = (edits: LanQueueEdit[]) => edits.flatMap(edit => ids(edit.tracks!))
const afterPlaying = (queue: LanQueueState) =>
  ids(queue.entries!.slice(queue.entries!.findIndex(entry => entry.id === queue.currentId) + 1).map(entry => entry.track))

/** 已发布的旧版主控：一条里只有一首歌，队列里已经有就挪第一份 */
function olderHost(queue: LanQueueState, edits: LanQueueEdit[]): LanQueueState {
  return edits.reduce((state, edit) => {
    expect(edit.tracks).toHaveLength(1)
    const [track] = edit.tracks!
    const moved = state.entries!.find(entry => entry.track.stableKey === track.stableKey) ?? { id: `new${track.audioId}`, track }
    const others = state.entries!.filter(entry => entry !== moved)
    const at = edit.placement === 'next' ? others.findIndex(entry => entry.id === state.currentId) + 1 : others.length
    return { ...state, entries: [...others.slice(0, at), moved, ...others.slice(at)] }
  }, queue)
}

/** 每首歌的大小是往多里估的，放完一轮还能再放几首，一直放到真的放不下 */
function fullOf(tracks: ListenTogetherTrack[]): LanQueueState {
  let queued: ListenTogetherTrack[] = []
  for (;;) {
    const more = fittingTracks(roomOf(queued), tracks.slice(queued.length))
    if (!more.length) return roomOf(queued)
    queued = [...queued, ...more]
  }
}

describe('what still fits into the room queue', () => {
  it('limits short songs by their number only, songs that are there already just move', () => {
    const queue = roomOf(numbers(0, 1_998).map(id => song(id)))
    expect(ids(fittingTracks(queue, [5_000, 3, 5_001, 5_002, 4].map(id => song(id))))).toEqual([5_000, 3, 5_001, 4])
  })

  it('takes as many long songs as can be sent, and the queue they make can be sent too', () => {
    const queue = roomOf(numbers(9_000, 10).map(id => song(id)))
    const offered = numbers(0, 1_500).map(longSong)
    const fitting = fittingTracks(queue, offered)
    expect(fitting.length).toBeLessThan(offered.length)
    expect(fitting).toEqual(offered.slice(0, fitting.length))
    expect(bytes({ type: 'LAN_QUEUE_EDIT', queueEdit: { type: 'INSERT', tracks: fitting } })).toBeLessThanOrEqual(MAX_BYTES)
    const sent = bytes({ type: 'LAN_QUEUE_STATE', queueState: roomOf([...queue.entries!.map(entry => entry.track), ...fitting]) })
    expect(sent).toBeLessThanOrEqual(MAX_BYTES)
    expect(sent).toBeGreaterThan(MAX_BYTES * 0.9)
  })

  it('lets the songs of a room that is full in bytes move, and counts a song that grew with its new size', () => {
    const full = fullOf(numbers(0, 1_500).map(longSong))
    expect(ids(fittingTracks(full, [2_000, 7, 2_001].map(longSong)))).toEqual([7])
    const queue = roomOf([...full.entries!.slice(0, -1).map(entry => entry.track), song(4_000)])
    expect(ids(fittingTracks(queue, [song(4_000)]))).toEqual([4_000])
    expect(fittingTracks(queue, [{ ...longSong(4_000), album: 'A'.repeat(4_000) }])).toEqual([])
  })
})

describe('adding many songs to a room', () => {
  it('sends one message to a host that takes them together', () => {
    const { edits, taken } = planInsertion(roomOf([song(0), song(1)]), [3, 0, 4, 3].map(id => song(id)), 'next')
    expect(edits).toEqual([{ type: 'INSERT', placement: 'next', tracks: [song(3), song(4)] }])
    expect([...taken].sort()).toEqual(['netease:0', 'netease:3', 'netease:4'])
  })

  it('makes no room by the playing song, the room keeps it as it is', () => {
    const full = fullOf([...numbers(0, 1_500).map(longSong)])
    let queue = full
    for (;;) {
      const more = fittingTracks(queue, numbers(3_000 + queue.entries!.length, 1).map(id => song(id)))
      if (!more.length) break
      queue = roomOf([...queue.entries!.map(entry => entry.track), ...more])
    }
    const refused = planInsertion(queue, [song(0), song(9_000)], 'next')
    expect(refused.edits).toEqual([])
    expect([...refused.taken]).toEqual(['netease:0'])
    expect(sentIds(planInsertion(queue, [song(1), song(9_000)], 'next').edits)).toEqual([1, 9_000])
  })

  it.each<InsertPlacement>(['end', 'next'])('puts a long playlist into its own order in several tries on an older host (%s)', placement => {
    // 第 3 首和最后一首本来就在队列里，排在别的歌中间；下一首播放后面还有别的歌时插不进去，另外有一条测试
    const waiting = placement === 'end' ? [0, 903, 700, 999] : [0, 903, 999]
    const playlist = numbers(902, 148)
    let queue = olderRoom(waiting)
    const counted = [1, 2, 3].map(() => {
      const { edits, taken } = planInsertion(queue, playlist.map(id => song(id)), placement)
      expect(edits.length).toBeLessThanOrEqual(100)
      queue = olderHost(queue, edits)
      const placed = playlist.filter(id => taken.has(`netease:${id}`))
      expect(afterPlaying(queue).slice(-placed.length)).toEqual(placed)
      return placed.length
    })
    expect(counted).toEqual([100, 148, 148])
    expect(ids(queue.entries!.map(entry => entry.track))).toEqual([...waiting.filter(id => !playlist.includes(id)), ...playlist])
    expect(planInsertion(queue, playlist.map(id => song(id)), placement).edits).toEqual([])
  })

  it('keeps the first hundred in order when others wait behind them on an older host', () => {
    const playlist = numbers(100, 150).map(id => song(id))
    const first = planInsertion(olderRoom([0, 1]), playlist, 'next')
    const queue = olderHost(olderRoom([0, 1]), first.edits)
    expect(afterPlaying(queue)).toEqual([...numbers(100, 100), 1])

    const again = planInsertion(queue, playlist, 'next')
    expect(again.edits).toEqual([])
    expect(playlist.filter(track => again.taken.has(track.stableKey))).toEqual(playlist.slice(0, 100))
  })

  it('counts a song that was played already only when it really moves', () => {
    const room = { ...olderRoom([0, 1]), currentId: '1' }
    const chosen = [0, ...numbers(100, 100)]
    const { edits, taken } = planInsertion(room, chosen.map(id => song(id)), 'next')
    expect(chosen.filter(id => taken.has(`netease:${id}`))).toEqual(chosen.slice(0, -1))
    expect(afterPlaying(olderHost(room, edits))).toEqual(chosen.slice(0, -1))
  })

  /** 同一批歌一直加到房间都收下，`placed` 是最后一次收下的 */
  function addUntilTaken(room: LanQueueState, chosen: number[], placement: InsertPlacement) {
    let queue = room, placed: number[] = [], rounds = 0
    for (; rounds < 12 && placed.length < chosen.length; rounds++) {
      const { edits, taken } = planInsertion(queue, chosen.map(id => song(id)), placement)
      expect(edits.length).toBeLessThanOrEqual(100)
      queue = olderHost(queue, edits)
      placed = chosen.filter(id => taken.has(`netease:${id}`))
      // 说收下了的歌都要在该在的位置上，中间不能夹着别的
      const row = afterPlaying(queue)
      const at = placement === 'end' ? row.lastIndexOf(chosen[0]) : 0
      expect(row.slice(at, at + placed.length)).toEqual(placed)
    }
    return { queue, placed, rounds }
  }

  it('lets no later song of the choice stay in front when nothing can be added behind another song', () => {
    const chosen = numbers(1, 101)
    const { queue, placed, rounds } = addUntilTaken(olderRoom([0, 101, ...numbers(1, 100), 500]), chosen, 'next')
    expect(rounds).toBe(1)
    expect(placed).toEqual(chosen)
    expect(afterPlaying(queue)).toEqual([...chosen, 500])
  })

  it.each<InsertPlacement>(['end', 'next'])('gets a long choice into order though its later songs wait among the first ones (%s)', placement => {
    const chosen = numbers(1, 400)
    const late = (from: number, count: number) => numbers(from, count).reverse()
    for (const waiting of [
      [350, ...numbers(1, 100)],
      [...numbers(1, 100), 350, ...numbers(101, 100)],
      [...late(250, 150), ...numbers(1, 100)],
      [...numbers(1, 100), ...late(250, 150)],
      [...chosen].reverse(),
    ]) {
      const { queue, placed } = addUntilTaken(olderRoom([0, ...waiting]), chosen, placement)
      expect(placed).toEqual(chosen)
      expect(afterPlaying(queue)).toEqual(chosen)
    }
  })

  it.each<[InsertPlacement, number[]]>([
    ['end', [5, 11, 12, 13, 14]],
    ['next', [11, 12, 13, 14, 5]],
  ])('keeps the order of a longer choice after a shorter one on an older host (%s)', (placement, order) => {
    const room = olderRoom([0, 5])
    const short = olderHost(room, planInsertion(room, [song(11), song(12)], placement).edits)
    const { edits, taken } = planInsertion(short, numbers(11, 4).map(id => song(id)), placement)
    expect(taken.size).toBe(5)
    expect(afterPlaying(olderHost(short, edits))).toEqual(order)
  })
})

describe('an older host whose queue has songs twice', () => {
  const insert = (queued: number[], chosen: number[], placement: InsertPlacement) => {
    const queue = olderRoom(queued)
    const { edits, taken } = planInsertion(queue, chosen.map(id => song(id)), placement)
    return { queue: afterPlaying(olderHost(queue, edits)), taken: chosen.filter(id => taken.has(`netease:${id}`)) }
  }

  it('leaves no second copy between the chosen songs', () => {
    expect(insert([0, 1, 2, 2], [1, 3, 2, 4], 'end').queue).toEqual([2, 1, 3, 2, 4])
    expect(insert([0, 1, 2, 2], [1, 2, 3], 'next').queue).toEqual([1, 2, 3, 2])
  })

  it('never reports a song as added that is not where it belongs', () => {
    for (let seed = 1; seed <= 3_000; seed++) {
      let state = seed
      const pick = (limit: number) => { state = (state * 48_271) % 2_147_483_647; return state % limit }
      const queued = [0, ...Array.from({ length: pick(8) }, () => 1 + pick(5))]
      const chosen = [...new Set(Array.from({ length: 1 + pick(5) }, () => 1 + pick(7)))]
      for (const placement of ['next', 'end'] as const) {
        const { queue, taken } = insert(queued, chosen, placement)
        const row = placement === 'next' ? queue.slice(0, taken.length) : queue.slice(queue.length - taken.length)
        expect(row, `${placement} ${queued} + ${chosen}`).toEqual(taken)
      }
    }
  })
})
