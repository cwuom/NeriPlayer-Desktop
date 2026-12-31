import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { roamingModeById, type RoamingMode } from '../roamingModes'
import {
  ROAMING_HANDOFF_TIMEOUT_MS, ROAMING_LATE_HANDOFF_MS, ROAMING_MAX_FETCH_ROUNDS, RoamingStation,
  type RoamingFailure, type RoamingPlayerPort, type RoamingState,
} from '../roamingStation'

const NIGHT = roamingModeById('NIGHT_EMO')!
const RELAX = roamingModeById('RELAX')!
const IDLE = { mode: null, starting: false }

const song = (id: number | string) => ({ id: `netease:${id}` }) as TrackInfo
const ids = (...values: Array<number | string>) => values.map(id => `netease:${id}`)

class FakePlayer implements RoamingPlayerPort {
  queue: TrackInfo[] = []
  epoch = 0
  index = -1
  account: string | null = 'a'
  playedBatchSizes: number[] = []
  heartbeatOff = 0
  /** 播放、加歌请求发出去了但队列没变（局域网房间等主控确认，或被拒绝） */
  detached = false
  /** 播放器不接这批歌（一起听里不能控制播放） */
  refuses = false
  /** 加歌时交过来的确认，局域网房间真正提交前会再问一次 */
  stillWanted: () => boolean = () => true
  /** 名单里的歌 */
  disliked = new Set<string>()
  /** 每次取歌有结果时拦下了哪些、用上了哪些 */
  settled: Array<{ held: string[], used: string[] }> = []
  onChange: () => void = () => {}

  queueIds = () => this.queue.map(track => track.id)
  queueEpoch = () => this.epoch
  currentId = () => this.queue[this.index]?.id ?? null
  remaining = () => this.index < 0 ? null : this.queue.slice(this.index + 1).filter(item => !this.disliked.has(item.id)).length
  accountKey = () => this.account
  turnOffHeartbeat = () => { this.heartbeatOff++ }
  dislikes: RoamingPlayerPort['dislikes'] = {
    blocks: item => this.disliked.has(item.id),
    blockedKeys: () => new Set(this.disliked),
    settle: (held, used) => { this.settled.push({ held: held.map(({ id }) => id), used: used.map(({ id }) => id) }) },
  }

  play = (songs: TrackInfo[]) => {
    if (this.refuses) return false
    this.playedBatchSizes.push(songs.length)
    if (!this.detached) this.replace(...songs)
    return true
  }

  append = (songs: TrackInfo[], stillWanted: () => boolean = () => true) => {
    this.stillWanted = stillWanted
    if (this.detached) return
    this.queue = [...this.queue, ...songs]
    this.onChange()
  }

  replace(...songs: TrackInfo[]) {
    this.queue = songs
    this.epoch++
    this.index = songs.length ? 0 : -1
    this.onChange()
  }

  remove(...removed: string[]) {
    this.queue = this.queue.filter(track => !removed.includes(track.id))
    this.onChange()
  }

  dislike(...values: string[]) {
    this.disliked = new Set(values)
    this.onChange()
  }

  moveTo(index: number) {
    this.index = index
    this.onChange()
  }
}

describe('RoamingStation', () => {
  let player: FakePlayer
  let station: RoamingStation
  let states: RoamingState[]
  let failures: RoamingFailure[]
  let requested: RoamingMode[]
  let nextBatch: () => TrackInfo[]
  let gate: Promise<void> | null

  beforeEach(() => {
    vi.useFakeTimers()
    let nextId = 1
    player = new FakePlayer()
    states = []
    failures = []
    requested = []
    gate = null
    nextBatch = () => Array.from({ length: 3 }, () => song(nextId++))
    station = new RoamingStation(player, {
      fetchBatch: async mode => {
        requested.push(mode)
        const pending = gate
        const batch = nextBatch()
        if (pending) await pending
        return batch
      },
      onState: state => states.push(state),
      onFailure: failure => failures.push(failure),
    })
    player.onChange = () => station.check()
  })

  afterEach(() => vi.useRealTimers())

  const settle = () => vi.advanceTimersByTimeAsync(0)
  const state = () => states.at(-1) ?? IDLE

  async function startNight() {
    void station.start(NIGHT)
    await settle()
  }

  function holdFetches() {
    let release!: () => void
    gate = new Promise(resolve => { release = resolve })
    return () => {
      gate = null
      release()
      return settle()
    }
  }

  it('plays the first batch right away and tops the queue up behind it', async () => {
    void station.start(NIGHT)
    expect(state()).toEqual({ mode: NIGHT, starting: true })
    await settle()

    // 第一批 3 首到手就开播；此时后面只剩 2 首，电台随即补了第二批
    expect(player.playedBatchSizes).toEqual([3])
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6))
    expect(requested).toHaveLength(2)
    expect(player.heartbeatOff).toBe(1)
    expect(state()).toEqual({ mode: NIGHT, starting: false })
  })

  it('still queues songs ahead for accounts that get one song per request', async () => {
    let id = 1
    nextBatch = () => [song(id++)]
    await startNight()
    expect(player.playedBatchSizes).toEqual([1])
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4))
  })

  it('refills only when a couple of songs remain', async () => {
    await startNight()
    player.moveTo(2)
    await settle()
    expect(player.queue).toHaveLength(6)
    player.moveTo(3)
    await settle()
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6, 7, 8, 9))
  })

  it('never queues the same song twice and stops asking when nothing new comes back', async () => {
    nextBatch = () => [song(1), song(2), song(3)]
    await startNight()
    expect(player.queueIds()).toEqual(ids(1, 2, 3))
    expect(requested).toHaveLength(1 + ROAMING_MAX_FETCH_ROUNDS)
  })

  it('skips refilled songs the user already queued by hand', async () => {
    await startNight()
    player.append([song(7)])
    player.moveTo(4)
    await settle()
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6, 7, 8, 9))
  })

  it('reports an empty station and leaves playback alone', async () => {
    nextBatch = () => []
    await startNight()
    expect(failures).toEqual(['empty'])
    expect(state()).toEqual(IDLE)
    expect(player.heartbeatOff).toBe(0)
    expect(player.queue).toEqual([])
  })

  it('reports a failed first fetch without touching playback', async () => {
    nextBatch = () => { throw new Error('offline') }
    await startNight()
    expect(failures).toEqual(['start_failed'])
    expect(state()).toEqual(IDLE)
    expect(player.playedBatchSizes).toEqual([])
  })

  it('ends when something else is played instead of appending to it', async () => {
    await startNight()
    const fetches = requested.length
    player.replace(song('x'), song('y'))
    await settle()
    expect(state()).toEqual(IDLE)
    expect(player.queueIds()).toEqual(ids('x', 'y'))
    expect(requested).toHaveLength(fetches)
  })

  it('ends when a playlist holding some of its songs, or the very same songs, is played', async () => {
    await startNight()
    player.replace(song(1), song(2), song(3))
    await settle()
    expect(state()).toEqual(IDLE)
    expect(player.queueIds()).toEqual(ids(1, 2, 3))

    await startNight()
    player.replace(...player.queue)
    await settle()
    expect(state()).toEqual(IDLE)
  })

  it('leaves a playlist started during the first fetch alone', async () => {
    const release = holdFetches()
    void station.start(NIGHT)
    player.replace(song('x'), song('y'))
    await release()
    expect(player.playedBatchSizes).toEqual([])
    expect(player.queueIds()).toEqual(ids('x', 'y'))
    expect(state()).toEqual(IDLE)
    expect(failures).toEqual([])
  })

  it('drops the first batch when the account changed while it was loading', async () => {
    const release = holdFetches()
    void station.start(NIGHT)
    player.account = 'b'
    await release()
    expect(player.playedBatchSizes).toEqual([])
    expect(state()).toEqual(IDLE)
    expect(failures).toEqual([])
  })

  it('does not refill a playlist started while the refill was loading', async () => {
    await startNight()
    const release = holdFetches()
    player.moveTo(3)
    player.replace(song('x'), song('y'))
    await release()
    expect(player.queueIds()).toEqual(ids('x', 'y'))
    expect(state()).toEqual(IDLE)
  })

  it('can fetch a refill again after dropping it because the queue changed', async () => {
    const batches = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [7, 8, 9]]
    nextBatch = () => (batches.shift() ?? []).map(song)
    await startNight()
    const release = holdFetches()
    player.moveTo(3)
    // 用户只是手动加了一首：这批作废，但电台还在
    player.append([song('x')])
    await release()
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6, 'x'))
    expect(state().mode).toBe(NIGHT)

    player.moveTo(4)
    await settle()
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6, 'x', 7, 8, 9))
  })

  it('discards a refill and ends when the user signs out meanwhile', async () => {
    await startNight()
    const release = holdFetches()
    player.moveTo(3)
    player.account = null
    await release()
    expect(player.queue).toHaveLength(6)
    expect(state()).toEqual(IDLE)
  })

  it('does not mistake songs already in the old queue for the start going through', async () => {
    player.replace(song(1), song('x'))
    player.detached = true
    void station.start(NIGHT)
    await settle()
    player.moveTo(1)
    await settle()
    expect(state()).toEqual({ mode: NIGHT, starting: true })

    player.detached = false
    player.replace(song(1), song(2), song(3))
    await settle()
    expect(state()).toEqual({ mode: NIGHT, starting: false })
  })

  it('waits for a queue that is replaced asynchronously', async () => {
    player.detached = true
    void station.start(NIGHT)
    await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS - 1)
    expect(state()).toEqual({ mode: NIGHT, starting: true })
    expect(player.heartbeatOff).toBe(0)

    player.detached = false
    player.replace(song(1), song(2), song(3))
    await settle()
    expect(state()).toEqual({ mode: NIGHT, starting: false })
    expect(player.heartbeatOff).toBe(1)
    expect(player.queue).toHaveLength(6)
  })

  it.each([
    ['only shares a song with it', [1, 'x', 'y']],
    ['holds all of its songs and more', [1, 2, 3, 'x']],
    ['is a part of it', [1, 2]],
  ])('leaves alone a list started while waiting for the room when it %s', async (_reason, list) => {
    player.detached = true
    void station.start(NIGHT)
    await settle()
    player.replace(...list.map(song))
    await settle()
    expect(state()).toEqual(IDLE)
    expect(player.queueIds()).toEqual(ids(...list))
    expect(requested).toHaveLength(1)
    expect(player.heartbeatOff).toBe(0)

    // 是用户换了别的，不是没播成，不用提示
    await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS)
    expect(failures).toEqual([])
  })

  it('reports a start the player never picks up', async () => {
    player.detached = true
    void station.start(NIGHT)
    await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS)
    expect(failures).toEqual(['not_played'])
    expect(state()).toEqual(IDLE)
    expect(player.heartbeatOff).toBe(0)
  })

  it('takes over when the room confirms the start after the time limit', async () => {
    player.replace(song('x'), song('y'))
    player.detached = true
    void station.start(NIGHT)
    await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS)
    expect(state()).toEqual(IDLE)

    player.detached = false
    player.replace(song(1), song(2), song(3))
    await settle()
    expect(state()).toEqual({ mode: NIGHT, starting: false })
    expect(player.heartbeatOff).toBe(1)
    expect(player.queue).toHaveLength(6)
  })

  it.each([
    ['another list with one of its songs is played', () => player.replace(song(1), song('x'))],
    ['another list was played before the same songs', () => { player.replace(song('x')); player.replace(song(1), song(2), song(3)) }],
    ['the account changed', () => { player.account = 'b'; player.replace(song(1), song(2), song(3)) }],
    ['the user ended it', () => { station.stop(); player.replace(song(1), song(2), song(3)) }],
    ['far too long has passed', async () => {
      await vi.advanceTimersByTimeAsync(ROAMING_LATE_HANDOFF_MS + 1)
      player.replace(song(1), song(2), song(3))
    }],
  ])('leaves a queue alone after the time limit when %s', async (_reason, change) => {
    player.detached = true
    void station.start(NIGHT)
    await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS)
    const fetches = requested.length
    await change()
    await settle()
    expect(state()).toEqual(IDLE)
    expect(requested).toHaveLength(fetches)
    expect(player.heartbeatOff).toBe(0)
  })

  it('keeps the running scene when the player refuses the new one', async () => {
    await startNight()
    player.refuses = true
    void station.start(RELAX)
    await settle()
    // 原因由播放器自己提示，电台不再等、也不再提示一遍
    expect(failures).toEqual([])
    expect(state()).toEqual({ mode: NIGHT, starting: false })
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6))
    expect(player.heartbeatOff).toBe(1)
  })

  it.each([
    ['another list is played', () => player.replace(song('x'))],
    ['the scene is ended', () => station.stop()],
    ['another scene is started', () => void station.start(RELAX)],
    ['the user signs out', () => { player.account = null }],
  ])('withdraws a refill still on its way to the room when %s', async (_reason, change) => {
    await startNight()
    player.detached = true
    player.moveTo(3)
    await settle()
    expect(player.stillWanted()).toBe(true)
    change()
    expect(player.stillWanted()).toBe(false)
  })

  it('does not keep fetching when appended songs are not accepted', async () => {
    await startNight()
    player.detached = true
    const fetches = requested.length
    player.moveTo(3)
    await settle()
    expect(requested).toHaveLength(fetches + 1)
    player.moveTo(4)
    await settle()
    expect(requested).toHaveLength(fetches + 2)
  })

  it('can fetch refilled songs again once the room host turned them down', async () => {
    const batches = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [7, 8, 9, 10], [7, 8, 9]]
    nextBatch = () => (batches.shift() ?? []).map(song)
    await startNight()
    player.detached = true
    player.moveTo(3)
    await settle()
    // 主控还没答复：不算放过，也不能重复要求加同一首
    expect(station.session()!.songIds).toEqual(ids(1, 2, 3, 4, 5, 6))
    player.moveTo(4)
    await settle()
    expect(batches).toHaveLength(1)

    await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS)
    player.detached = false
    player.moveTo(5)
    await settle()
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6, 7, 8, 9))
  })

  it('keeps refilled songs that the room host accepted late', async () => {
    await startNight()
    player.detached = true
    player.moveTo(3)
    await settle()
    player.detached = false
    player.append([song(7), song(8), song(9)])
    // 进过队列就算放过，之后被删掉也不再加回来
    player.remove(...ids(8))
    await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS)
    expect(station.session()!.songIds).toEqual(ids(1, 2, 3, 4, 5, 6, 7, 8, 9))
  })

  it('remembers songs the room host accepted after it had given up on them', async () => {
    const batches = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [], [], [], [], [7, 8, 9, 10]]
    nextBatch = () => (batches.shift() ?? []).map(song)
    await startNight()
    player.detached = true
    player.moveTo(3)
    await settle()
    await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS)
    expect(station.session()!.songIds).toEqual(ids(1, 2, 3, 4, 5, 6))

    player.detached = false
    player.append([song(7), song(8), song(9)])
    expect(station.session()!.songIds).toEqual(ids(1, 2, 3, 4, 5, 6, 7, 8, 9))
    // 用户删掉其中一首，下一批里又有它，也不再加回来
    player.remove(...ids(8))
    player.moveTo(6)
    await settle()
    player.moveTo(7)
    await settle()
    expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6, 7, 9, 10))
  })

  it('returns to the running scene when a new one fails to start', async () => {
    await startNight()
    const working = nextBatch
    nextBatch = () => { throw new Error('offline') }
    void station.start(RELAX)
    await settle()
    expect(failures).toEqual(['start_failed'])
    expect(state()).toEqual({ mode: NIGHT, starting: false })

    nextBatch = working
    player.moveTo(3)
    await settle()
    expect(player.queue).toHaveLength(9)
    expect(requested.at(-1)).toBe(NIGHT)
  })

  it('does not revive the previous scene once its queue is gone', async () => {
    await startNight()
    const release = holdFetches()
    void station.start(RELAX)
    player.replace(song('x'))
    await release()
    expect(state()).toEqual(IDLE)
    expect(player.queueIds()).toEqual(ids('x'))
  })

  it('only plays the last scene when the user switches quickly', async () => {
    const release = holdFetches()
    void station.start(NIGHT)
    void station.start(RELAX)
    await release()
    expect(player.playedBatchSizes).toEqual([3])
    expect(state()).toEqual({ mode: RELAX, starting: false })
    expect(failures).toEqual([])
  })

  it('keeps going however many songs are added or removed by hand', async () => {
    await startNight()
    player.append(Array.from({ length: 10 }, (_, index) => song(`x${index}`)))
    player.remove(...ids(2, 3, 4, 5, 6))
    await settle()
    expect(state().mode).toBe(NIGHT)

    player.moveTo(8)
    await settle()
    expect(player.queueIds().slice(-3)).toEqual(ids(7, 8, 9))
    player.remove(...player.queueIds())
    expect(state()).toEqual(IDLE)
  })

  it('waits for the next song before retrying a failed refill', async () => {
    await startNight()
    const working = nextBatch
    nextBatch = () => { throw new Error('offline') }
    player.moveTo(3)
    await settle()
    const fetches = requested.length
    player.onChange()
    await settle()
    expect(requested).toHaveLength(fetches)
    expect(state().mode).toBe(NIGHT)

    nextBatch = working
    player.moveTo(4)
    await settle()
    expect(player.queue).toHaveLength(9)
  })

  it('stops refilling once the user ends it', async () => {
    await startNight()
    const fetches = requested.length
    station.stop()
    player.moveTo(5)
    await settle()
    expect(state()).toEqual(IDLE)
    expect(requested).toHaveLength(fetches)
    expect(player.queue).toHaveLength(6)
  })

  it('ending during the first fetch keeps the current queue', async () => {
    player.replace(song('x'))
    const release = holdFetches()
    void station.start(NIGHT)
    station.stop()
    await release()
    expect(player.queueIds()).toEqual(ids('x'))
    expect(state()).toEqual(IDLE)
    expect(failures).toEqual([])
  })

  it('hands its session to a rebuilt page, which goes on refilling', async () => {
    expect(station.session()).toBeNull()
    await startNight()
    const session = station.session()!
    expect(session).toEqual({ modeId: 'NIGHT_EMO', songIds: ids(1, 2, 3, 4, 5, 6) })

    station.stop()
    player.index = 4
    station.restore(NIGHT, session.songIds)
    await settle()
    expect(state()).toEqual({ mode: NIGHT, starting: false })
    expect(player.queue).toHaveLength(9)
  })

  it('does not take over a queue that is no longer its own', async () => {
    player.replace(song('x'), song('y'))
    station.restore(NIGHT, ids(1, 2, 3))
    await settle()
    expect(states).toEqual([])
    expect(requested).toEqual([])
  })

  describe('with a dislike list', () => {
    const batches = (...values: number[][]) => {
      let round = 0
      nextBatch = () => (values[round++] ?? values.at(-1)!).map(song)
    }

    it('leaves disliked songs out and can take them once they are freed', async () => {
      player.dislike(...ids(2, 3))
      batches([1, 2, 3], [2, 4, 5], [3, 6, 7])
      await startNight()
      expect(player.queueIds()).toEqual(ids(1, 4, 5, 6, 7))
      expect(player.settled).toEqual([
        { held: ids(2, 3), used: ids(1) }, { held: ids(2), used: ids(4, 5) }, { held: ids(3), used: ids(6, 7) },
      ])
      player.disliked = new Set()
      player.moveTo(2)
      await settle()
      expect(player.queueIds()).toEqual(ids(1, 4, 5, 6, 7, 3))
    })

    it('says so when everything is disliked, and stops asking a source that repeats itself', async () => {
      player.dislike(...ids(1, 2))
      batches([1, 2], [2, 1])
      await startNight()
      expect(requested).toHaveLength(2)
      expect(failures).toEqual(['all_disliked'])
      expect(state()).toEqual(IDLE)
      expect(player.settled).toEqual([{ held: ids(1, 2), used: [] }])
    })

    it('counts only the songs that will play when it decides to refill', async () => {
      batches([1, 2, 3, 4, 5], [6, 7])
      await startNight()
      expect(requested).toHaveLength(1)
      player.dislike(...ids(4, 5))
      await settle()
      expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6, 7))
    })

    it('tries again on the same song only after one of the held songs is freed', async () => {
      batches([1], [2, 3])
      player.dislike(...ids(2, 3, 9))
      await startNight()
      expect(failures).toEqual(['all_disliked'])
      const asked = requested.length
      player.dislike(...ids(2, 3))
      await settle()
      expect(requested).toHaveLength(asked)
      player.dislike(...ids(2))
      await settle()
      expect(player.queueIds()).toEqual(ids(1, 3))
    })

    it('tries again after any entry is freed when the last request failed', async () => {
      player.dislike(...ids(9))
      batches([1, 2, 3, 4], [5, 6])
      await startNight()
      const working = nextBatch
      nextBatch = () => { throw new Error('offline') }
      player.moveTo(3)
      await settle()
      nextBatch = working
      player.onChange()
      await settle()
      expect(player.queueIds()).toEqual(ids(1, 2, 3, 4))
      player.dislike()
      await settle()
      expect(player.queueIds()).toEqual(ids(1, 2, 3, 4, 5, 6))
    })

    it('does not count skips for a batch that came back too late', async () => {
      batches([1, 2, 3, 4], [5, 6])
      await startNight()
      player.settled = []
      player.dislike(...ids(5))
      let open = () => {}
      gate = new Promise(resolve => { open = resolve })
      player.moveTo(2)
      player.remove(...ids(1))
      player.replace(song(90))
      open()
      await settle()
      expect(player.settled).toEqual([])
    })
  })
})
