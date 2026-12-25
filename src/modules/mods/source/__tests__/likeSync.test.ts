import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ModFailure } from '../../failure'
import { emptyLedger, ledgerText, readLedger, type LikeLedger } from '../likeLedger'
import { LikeSync, LIKES_OFF, NO_FAVORITES } from '../likeSync'

/** 两边各自的样子，和手机端的 LikeSyncTest 是同一组情况 */
const fresh = () => ({
  mine: new Map<string, string>() as ReadonlyMap<string, string> | null,
  theirs: new Set<string>(),
  writes: [] as string[],
  told: [] as string[],
  notes: [] as string[],
  asked: 0,
  broken: (() => null) as (id: string) => ModFailure | null,
  silent: false,
  full: false,
  unreadable: false,
  /** 平台要过多久才回答 */
  slow: null as Promise<void> | null,
  ledger: emptyLedger('a') as LikeLedger,
})
let world = fresh()

const start = () => new LikeSync<string>({
  async like(id, liked) {
    world.writes.push(`${id}:${liked}`)
    await world.slow
    const failure = world.broken(id)
    if (failure) throw failure
    if (liked) world.theirs.add(id)
    else world.theirs.delete(id)
  },
  async liked(ids) {
    world.asked += ids.length
    await world.slow
    return world.silent ? [] : ids.map(id => (id === 'unsure' ? null : world.theirs.has(id)))
  },
  bare: id => id,
  note: message => { world.notes.push(message) },
  tell: error => { world.told.push(error.message) },
}, {
  current: async () => world.mine,
  async add(ids) {
    if (world.full) throw new ModFailure('no space left')
    world.mine = new Map([...world.mine ?? [], ...ids.map(id => [id, id] as const)])
  },
  async remove(ids) { world.mine = new Map([...world.mine ?? []].filter(([id]) => !ids.includes(id))) },
}, {
  async read() {
    if (world.unreadable) throw new ModFailure('read error')
    return world.ledger
  },
  async write(ledger) {
    if (world.full) throw new ModFailure('no space left')
    world.ledger = ledger
  },
})
let sync = start()

const set = (...ids: string[]) => { world.mine = new Map(ids.map(id => [id, id])) }
const mine = () => [...world.mine?.keys() ?? []]
const numbers = (count: number) => Array.from({ length: count }, (_, index) => String(index))
const shared = (...ids: string[]): LikeLedger => ({ ...emptyLedger('a'), shared: new Set(ids) })
const look = (id: string) => sync.look(id, id)

describe('favorites that follow a platform account', () => {
  beforeEach(() => {
    world = fresh()
    sync = start()
  })

  it('likes a favorite once and undoes it', async () => {
    set('1')
    await sync.push()
    await sync.push()
    expect(world.writes).toEqual(['1:true'])
    set()
    await sync.push()
    expect(world.writes).toEqual(['1:true', '1:false'])
    expect(world.ledger.shared.size).toBe(0)
  })

  it('keeps the favorite when a like fails and says so once', async () => {
    world.broken = () => new ModFailure('offline')
    set('1', '2')
    await sync.push()
    expect(mine()).toEqual(['1', '2'])
    expect(world.told).toHaveLength(1)
    await sync.push()
    expect(world.writes).toEqual(['1:true', '2:true'])
    world.broken = () => null
    set('2')
    await sync.push()
    expect(world.writes).toEqual(['1:true', '2:true', '1:false'])
    sync = start()
    await sync.push()
    expect([...world.theirs]).toEqual(['2'])
    expect(world.told).toHaveLength(1)
    expect(world.ledger).toEqual(shared('2'))
  })

  it('waits instead of sending everything again when the record cannot be read', async () => {
    world.ledger = shared('1')
    world.unreadable = true
    set('1', '2')
    expect(await sync.check()).toBe(false)
    await sync.push()
    await look('3')
    expect([world.writes, world.asked]).toEqual([[], 0])
    world.unreadable = false
    await sync.push()
    expect(world.writes).toEqual(['2:true'])
  })

  it('tries again when a favorite could not be saved', async () => {
    world.theirs.add('1')
    world.full = true
    await look('1')
    expect(mine()).toEqual([])
    expect(world.ledger).toEqual(shared())
    world.full = false
    await look('1')
    expect(mine()).toEqual(['1'])
    expect(world.writes).toEqual([])
  })

  it('checks a large collection part by part', async () => {
    const ids = numbers(2_500)
    const gone = ['5', '1500', '2400']
    world.theirs = new Set(ids.filter(id => !gone.includes(id)))
    world.ledger = shared(...ids)
    set(...ids)
    const missing = () => ids.filter(id => !world.mine!.has(id))
    expect(await sync.check()).toBe(true)
    expect(world.asked).toBe(1_000)
    expect(missing()).toEqual(['5'])
    sync = start()
    await sync.check()
    expect(missing()).toEqual(['5', '1500'])
    await sync.check()
    expect(missing()).toEqual(gone)
    expect(world.ledger.next).toBe(0)
  })

  it('protects a new like outside the part that is asked', async () => {
    const ids = numbers(1_001)
    world.theirs = new Set(ids.slice(0, 1_000))
    world.ledger = shared(...ids.slice(0, 1_000))
    set(...ids)
    await sync.push()
    expect(world.writes).toEqual(['1000:true'])
    world.theirs.delete('1000')
    await sync.check()
    await sync.check()
    expect(mine()).toContain('1000')
  })

  it('stops after a few failures in a row, and at once when every song is concerned', async () => {
    world.broken = () => new ModFailure('limited')
    set('1', '2', '3', '4', '5')
    await sync.push()
    expect(world.writes).toHaveLength(3)
    expect(world.told).toHaveLength(1)

    world = { ...fresh(), broken: () => new ModFailure('expired', 'account-expired') }
    sync = start()
    set('1', '2')
    await sync.push()
    expect(world.writes).toHaveLength(1)
    world.broken = () => null
    await sync.push()
    expect([...world.theirs]).toEqual(['1', '2'])
  })

  it('does not call it a failure when the user turned it off', async () => {
    world.broken = () => new ModFailure('off', LIKES_OFF)
    set('1', '2')
    await sync.push()
    expect([world.writes.length, world.told]).toEqual([1, []])
    expect(world.ledger).toEqual(shared())
  })

  it('drops songs that were unliked elsewhere, but only those it has seen on both sides', async () => {
    world.theirs.add('1')
    set('1', '2', 'unsure')
    expect(await sync.check()).toBe(true)
    expect(mine()).toEqual(['1', '2', 'unsure'])
    await sync.push()
    expect(world.writes).toEqual(['2:true', 'unsure:true'])
    await sync.check()
    world.theirs = new Set(['2'])
    await sync.check()
    expect(mine()).toEqual(['2', 'unsure'])
    world.writes = []
    await sync.push()
    expect(world.writes).toEqual([])
  })

  it('does not believe a list that has not caught up, or one where everything is gone', async () => {
    set('1')
    await sync.push()
    world.theirs.clear()
    await sync.check()
    expect(mine()).toEqual(['1'])
    await sync.check()
    expect(mine()).toEqual([])

    world = fresh()
    sync = start()
    world.theirs = new Set(numbers(30))
    set(...numbers(30))
    await sync.check()
    world.theirs.clear()
    await sync.check()
    expect(mine()).toHaveLength(30)
    expect(world.notes).toEqual([expect.stringContaining('30')])
  })

  it('adds the song that plays when it is liked there, unless the user removed it here', async () => {
    world.theirs = new Set(['1', '2'])
    await look('1')
    expect(mine()).toEqual(['1'])
    set()
    await sync.push()
    await look('1')
    expect(mine()).toEqual([])
    expect(world.theirs.has('1')).toBe(false)
    const before = world.asked
    await look('3')
    await look('3')
    expect(world.asked).toBe(before + 1)
  })

  it('ignores an answer that does not fit and asks again later', async () => {
    world.theirs.add('2')
    set('1')
    world.silent = true
    expect(await sync.check()).toBe(false)
    await look('2')
    expect([world.notes.length, mine()]).toEqual([2, ['1']])
    world.silent = false
    await look('2')
    expect(mine()).toEqual(['1', '2'])
  })

  it('does nothing while the favorites cannot be read', async () => {
    world.ledger = shared('1')
    world.mine = null
    await sync.push()
    expect(await sync.check()).toBe(false)
    expect(world.writes).toEqual([])
  })

  it('takes the likes of the account before anything was ever a favorite', async () => {
    world.mine = NO_FAVORITES
    world.theirs = new Set(['1'])
    expect(await sync.check()).toBe(true)
    await sync.push()
    await look('1')
    expect([mine(), world.writes]).toEqual([['1'], []])
    await sync.push()
    expect(world.writes).toEqual([])
  })

  it('never unlikes everything because the library was lost', async () => {
    world.ledger = { ...shared('1', '2'), failed: new Map([['3', true]]) }
    world.theirs = new Set(['1', '2', '3'])
    world.mine = NO_FAVORITES
    await sync.push()
    expect([world.writes, world.ledger]).toEqual([[], emptyLedger('a')])
    // 之后收藏了第一首歌，也不能把以前的当成取消了
    set('9')
    await sync.push()
    expect(world.writes).toEqual(['9:true'])
  })

  /** 平台还没回答时停下，然后它才回答 */
  async function stopDuring(work: () => Promise<unknown>) {
    let answer = () => {}
    world.slow = new Promise((resolve) => { answer = resolve })
    const done = work()
    await vi.waitFor(() => expect(world.asked + world.writes.length).toBeGreaterThan(0))
    sync.stop()
    answer()
    await done
  }

  it('ignores an answer that comes after it was stopped', async () => {
    // 换了账号以后，原来那个账号说没有喜欢的，不能从收藏里删掉
    world.ledger = shared('1')
    set('1')
    await stopDuring(() => sync.check())
    expect([mine(), world.ledger]).toEqual([['1'], shared('1')])
    ;[sync, world] = [start(), fresh()]
    world.theirs = new Set(['2'])
    await stopDuring(() => look('2'))
    expect([mine(), world.ledger]).toEqual([[], shared()])
  })

  it('asks nothing more after it was stopped', async () => {
    const ids = numbers(250)
    world.ledger = shared(...ids)
    set(...ids)
    await stopDuring(() => sync.check())
    expect([world.asked, mine().length, world.ledger]).toEqual([100, 250, shared(...ids)])
  })

  it('stops between two songs it was changing', async () => {
    world.ledger = shared('1', '2')
    set('1', '2')
    const take = sync['favorites'].remove
    sync['favorites'].remove = async (songs) => { await take(songs); sync.stop() }
    await sync.check()
    sync['favorites'].remove = take
    expect([mine(), world.ledger]).toEqual([['2'], shared('1', '2')])
  })

  it('neither sends nor records anything after it was stopped while sending', async () => {
    set('1', '2')
    await stopDuring(() => sync.push())
    expect([world.writes, world.ledger]).toEqual([['1:true'], shared()])
  })

  it('keeps what the platform was already told, and sends nothing more', async () => {
    set('1', '2', '3')
    const usual = world.broken
    world.broken = (id) => {
      if (id === '2') sync.stop()
      return id === '2' ? new ModFailure('mod is not running') : usual(id)
    }
    await sync.push()
    expect(world.writes).toEqual(['1:true', '2:true'])
    expect(world.ledger).toEqual(shared('1'))
    expect(world.told).toEqual([])
  })

  it('starts over for another account and for a damaged record', () => {
    const ledger = { ...shared('1', '2'), failed: new Map([['3', true]]), next: 7 }
    expect(readLedger(ledgerText(ledger), 'a')).toEqual(ledger)
    for (const text of [ledgerText(ledger).replace('"a"', '"b"'), null, '{', '[1]']) expect(readLedger(text, 'a')).toEqual(emptyLedger('a'))
  })
})
