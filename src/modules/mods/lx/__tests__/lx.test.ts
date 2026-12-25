import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import { preferredQuality } from '../../source/levels'
import { attemptsFor } from '../attempts'
import { LxMatches } from '../matches'
import { interval, musicInfo } from '../musicInfo'
import { homeOf, lxSongRefOf, lxTrackId } from '../platforms'
import { firstAnswer } from '../race'
import { SharedWork } from '../sharedWork'
import { SlowAttempts } from '../slowAttempts'

const track = (id: string, over = {}) =>
  ({ id, title: '晚风来信', artist: '林见 / 小满', album: '夏夜', durationMs: 215_000, coverUrl: '', audioUrl: '', ...over })
const script = (id: string, sources: Record<string, string[]>) => modOf({
  id, allowed: ['source'],
  contributions: { lxSources: Object.fromEntries(Object.entries(sources).map(([key, qualities]) => [key, { name: key, qualities }])) },
})

beforeEach(() => { vi.useFakeTimers() })
afterEach(() => { vi.useRealTimers() })

describe('LX song ids', () => {
  it('are the same as on the phone and can be read back', () => {
    const id = lxTrackId({ platform: 'kg', id: { songmid: '1', albumId: '2', hash: 'h', hashes: { '320k': 'x' }, albumAudioId: '9' } })!
    expect(atob(id.split(':').pop()!)).toBe('kg:{"songmid":"1","albumId":"2","hash":"h","hashes":{"320k":"x"},"albumAudioId":"9"}')
    expect(lxSongRefOf({ id })).toEqual({ platform: 'kg', id: { songmid: '1', albumId: '2', hash: 'h', hashes: { '320k': 'x' }, albumAudioId: '9' } })
  })

  it('only knows its own songs', () => {
    expect(lxSongRefOf({ id: 'netease:1' })).toBeNull()
    expect(homeOf(track('netease:42'))).toEqual({ platform: 'wy', id: { songmid: '42', albumId: '0' } })
    expect(homeOf(track('youtube:42'))).toBeNull()
  })
})

describe('LX music info', () => {
  const song = { title: '晚风来信', artist: '林见 / 小满', album: '', coverUrl: null, durationMs: 215_900 }

  it('writes numbers as numbers', () => {
    expect(musicInfo('wy', song, { songmid: '42', albumId: '7' }, ['128k'])).toEqual({
      name: '晚风来信', singer: '林见、小满', source: 'wy', songmid: 42, interval: '03:35', albumName: null, img: '', typeUrl: {}, albumId: 7,
      types: [{ type: '128k', size: null }], _types: { '128k': { size: null } },
    })
  })

  it('adds the fields each platform needs', () => {
    expect(musicInfo('tx', song, { songmid: '003abc', songId: '55' }, [])).toMatchObject({ songmid: '003abc', strMediaMid: '003abc', albumMid: '', songId: 55, albumId: '' })
    const kugou = musicInfo('kg', song, { songmid: '1', hash: 'low', hashes: { '320k': 'high' }, albumAudioId: '6' }, ['128k', '320k'])
    expect(kugou).toMatchObject({ hash: 'low', albumAudioId: 6, _types: { '128k': { hash: 'low' }, '320k': { hash: 'high' } } })
    expect(interval(-5)).toBe('00:00')
  })
})

describe('LX attempts', () => {
  const mods = [script('lx.one', { wy: ['128k', '320k'], tx: ['128k', 'flac'] }), script('lx.two', { wy: ['320k'] })]
  const names = (slow = '') => attemptsFor('wy', preferredQuality('exhigh'), mods, key => key === slow).map(attempt => attempt.key)

  it('starts with the home platform and takes turns between scripts', () => {
    expect(names()).toEqual(['lx.one wy 320k', 'lx.one wy 128k', 'lx.two wy 320k', 'lx.one tx 128k'])
  })

  it('leaves the slow ones for last', () => {
    expect(names('lx.one wy 320k').pop()).toBe('lx.one wy 320k')
  })

  it('calls an attempt slow after two long waits, for ten minutes', () => {
    const slow = new SlowAttempts()
    const wait = () => { const at = Date.now(); vi.advanceTimersByTime(3_000); slow.gaveUp('a', at) }
    wait()
    expect(slow.isSlow('a')).toBe(false)
    wait()
    expect(slow.isSlow('a')).toBe(true)
    vi.advanceTimersByTime(10 * 60 * 1000)
    expect(slow.isSlow('a')).toBe(false)
    slow.answered('a')
    slow.gaveUp('a', Date.now())
    expect(slow.isSlow('a')).toBe(false)
  })
})

const after = <T>(ms: number, value: T) => new Promise<T>(done => setTimeout(() => done(value), ms))

describe('the race between attempts', () => {
  const pace = { patienceMs: 1_500, graceMs: 700, parallel: 2 }
  const run = async (delays: [number, string | null][]) => {
    const asked: number[] = []
    let answer: string | null | undefined
    void firstAnswer([...delays.keys()], pace, index => { asked.push(index); return after(...delays[index]) }).then(value => { answer = value })
    await vi.advanceTimersByTimeAsync(60_000)
    return { answer, asked }
  }

  it('asks the next one at once after a failure', async () => {
    expect(await run([[10, null], [10, 'b'], [10, 'c']])).toEqual({ answer: 'b', asked: [0, 1] })
  })

  it('does not wait for a silent one, but prefers it when it is just late', async () => {
    expect(await run([[30_000, 'a'], [100, 'b']])).toEqual({ answer: 'b', asked: [0, 1] })
    expect(await run([[2_000, 'a'], [100, 'b']])).toEqual({ answer: 'a', asked: [0, 1] })
  })

  it('never runs more than allowed and ends without an answer', async () => {
    expect((await run([[30_000, null], [30_000, null], [10, 'c']])).asked).toEqual([0, 1, 2])
    expect(await run([[5, null]])).toEqual({ answer: null, asked: [0] })
    expect(await run([])).toEqual({ answer: null, asked: [] })
  })

  it('stops when nobody needs the answer', async () => {
    const stop = new AbortController()
    const ask = vi.fn(() => after(10_000, 'a'))
    const answer = firstAnswer([1, 2, 3], pace, ask, stop.signal)
    stop.abort()
    expect(await answer).toBeNull()
    await vi.advanceTimersByTimeAsync(20_000)
    expect(ask).toHaveBeenCalledTimes(1)
  })
})

describe('shared work', () => {
  it('is done once for everyone who asks meanwhile', async () => {
    const shared = new SharedWork<string>(1_000)
    const start = vi.fn(() => after(3_000, 'a'))
    const first = shared.await('k', 1_000, start)
    await vi.advanceTimersByTimeAsync(1_000)
    expect(await first).toBeNull()
    const second = shared.await('k', 5_000, start)
    await vi.advanceTimersByTimeAsync(2_000)
    expect(await second).toBe('a')
    expect(start).toHaveBeenCalledTimes(1)
  })

  it('is given up when nobody comes back', async () => {
    const shared = new SharedWork<string>(1_000)
    let signal: AbortSignal | undefined
    const start = (given: AbortSignal) => { signal = given; return after(30_000, 'a') }
    void shared.await('k', 500, start)
    await vi.advanceTimersByTimeAsync(1_600)
    expect(signal?.aborted).toBe(true)
  })
})

describe('matching songs on other platforms', () => {
  const found = { title: '晚风来信', artist: '林见', album: '夏夜', durationMs: 215_000, coverUrl: '', id: { songmid: 'm1' } }

  it('searches once and remembers misses for a while', async () => {
    const search = vi.fn(async () => [found])
    const matches = new LxMatches(Date.now, search)
    const [a, b] = await Promise.all([matches.idOn('tx', track('netease:1')), matches.idOn('tx', track('netease:1'))])
    expect([a, b]).toEqual([{ songmid: 'm1' }, { songmid: 'm1' }])
    expect(search).toHaveBeenCalledTimes(1)
    search.mockResolvedValue([])
    expect(await matches.idOn('tx', track('netease:2', { title: '别的歌' }))).toBeNull()
    const asked = search.mock.calls.length
    expect(await matches.idOn('tx', track('netease:2', { title: '别的歌' }))).toBeNull()
    expect(search).toHaveBeenCalledTimes(asked)
  })

  it('uses the id of the home platform directly and survives failed searches', async () => {
    const search = vi.fn(() => Promise.reject(new Error('offline')))
    const matches = new LxMatches(Date.now, search)
    expect(await matches.idOn('wy', track('netease:42'))).toEqual({ songmid: '42', albumId: '0' })
    expect(await matches.idOn('kg', track('netease:42'))).toBeNull()
  })
})
