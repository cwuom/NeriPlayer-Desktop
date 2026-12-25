import { describe, expect, it } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import type { LyricLine, TrackInfo } from '@/types/track'
import { formatOf, pickDownloads } from '../downloads'
import { lineReport, untilNextLine } from '../lyrics'
import { collectionOf } from '../collections'
import { asPlace, menuEntries, type MenuSubject } from '../menu'
import { inParallel } from '../parallel'
import { keepingOwn, newSongs, placeOf } from '../queues'

const song = (id: string, over: Partial<TrackInfo> = {}): TrackInfo => (
  { id, title: id, artist: '', album: '', durationMs: 0, coverUrl: '', audioUrl: '', ...over }
)
const ids = (songs: readonly TrackInfo[]) => songs.map(({ id }) => id)

describe('queues arranged by a mod', () => {
  it('keeps the entries that are already in the queue', () => {
    const own = [song('a', { playlistKey: 'k1' }), song('b')]
    const kept = keepingOwn(own, [song('b'), song('a'), song('new')])
    expect([kept[0] === own[1], kept[1] === own[0], kept[2].id]).toEqual([true, true, 'new'])
    expect(placeOf(kept, own[0])).toBe(1)
  })
  it('adds each new song once', () => {
    expect(ids(newSongs([song('a')], [song('a'), song('b'), song('b'), song('c')]))).toEqual(['b', 'c'])
  })
  it('tells the parts of a video apart, which may share one id', () => {
    const part = (cid: string) => song('bilibili:1', { title: cid, album: cid && `Bilibili|${cid}` })
    const own = [part('11'), part('22')]
    expect([placeOf(own, part('22')), placeOf(own, part('33'))]).toEqual([1, -1])
    expect(keepingOwn(own, [part('22'), part('11')])).toEqual([own[1], own[0]])
    expect(keepingOwn(own, [part('22')])[0]).toBe(own[1])
    expect(newSongs(own, [part('22'), part('33'), part('33')]).map(({ title }) => title)).toEqual(['33'])
    // 整个视频放起来以后才查出是哪一集
    expect([placeOf([part('11')], part('')), newSongs([part('11')], [part('')])]).toEqual([0, []])
  })
})

describe('downloads', () => {
  const file = (title: string, downloadedAt: number) => ({ title, artist: 'Ann', album: '', filePath: `/m/${title}.FLAC`, fileSize: 1, downloadedAt })
  it('lists the newest first and searches all three names', () => {
    const all = [file('one', 1), file('two', 2)]
    expect(pickDownloads(all, '').map(({ title }) => title)).toEqual(['two', 'one'])
    expect(pickDownloads(all, ' ONE ').map(({ title }) => title)).toEqual(['one'])
    expect(pickDownloads(all, 'ann')).toHaveLength(2)
  })
  it('reads the format from the file name', () => {
    expect([formatOf('/a/b.FLAC'), formatOf('/a.b/c'), formatOf('x.toolong')]).toEqual(['flac', '', ''])
  })
})

describe('the line being sung', () => {
  const line = (startMs: number, text: string): LyricLine => ({ startMs, durationMs: 0, text, words: [], translation: '' }) as unknown as LyricLine
  const lines = [line(1_000, '一'), line(3_000, ' '), line(5_000, '二')]
  it('is none between two lines', () => {
    expect(lineReport(lines, 0, 200)).toMatchObject({ index: 0, text: '一', startMs: 800, endMs: 2_800, translation: null })
    expect(lineReport(lines, 1, 0).index).toBe(-1)
    expect(lineReport(lines, -1, 0).index).toBe(-1)
  })
  it('knows how long until the next one', () => {
    expect([untilNextLine(lines, -1, 400), untilNextLine(lines, 0, 1_500), untilNextLine(lines, 2, 9_000)]).toEqual([600, 1_500, null])
  })
})

describe('menu items of mods', () => {
  const item = (over: object) => ({ id: 'one', title: '做点什么', icon: null, sources: [], targets: ['song'], ...over })
  const subject = (kind: MenuSubject['kind'], ...sources: string[]): MenuSubject => ({ kind, sources, value: () => ({ id: '1' }) })
  const mod = modOf({ allowed: ['ui.menu'], contributions: { menu: [
    item({}), item({ id: 'two', sources: ['netease'] }), item({ id: 'three', targets: ['songs', 'playlist'] }),
  ] } })
  const found = (given: MenuSubject, mods = [mod]) => menuEntries(mods, given).map(({ itemId }) => itemId)

  it('are only shown for what they are about', () => {
    expect(found(subject('song', 'netease'))).toEqual(['one', 'two'])
    expect(found(subject('song', 'local'))).toEqual(['one'])
    expect(found(subject('songs', 'local', 'netease'))).toEqual(['three'])
    expect(found(subject('artist', 'netease'))).toEqual([])
  })
  it('are gone when the mod stops or loses the permission', () => {
    expect(found(subject('song'), [{ ...mod, running: false }])).toEqual([])
    expect(found(subject('song'), [{ ...mod, allowed: [] }])).toEqual([])
  })
  it('say which playlist was meant', () => {
    expect(collectionOf({ source: 'netease', id: 7, name: '歌单', trackCount: 3 })).toMatchObject({ platform: 'netease', kind: 'playlist', id: '7', title: '歌单', songCount: 3 })
    expect(collectionOf({ source: 'bili', id: 9, biliKind: 'COLLECTION', name: 'x', trackCount: 0 })?.id).toBe('season:9')
    expect(collectionOf({ source: 'youtubeMusic', browseId: 'VLPL1', name: 'x', trackCount: 0 })?.id).toBe('PL1')
    expect(collectionOf(null)).toBeNull()
    expect(asPlace(subject('playlist'))).toEqual({ kind: 'playlist', value: { id: '1' } })
  })
})

describe('work done side by side', () => {
  it('keeps the order and runs only a few at once', async () => {
    let [running, most] = [0, 0]
    const answers = await inParallel([3, 1, 2], 2, async (ms) => {
      most = Math.max(most, ++running)
      await new Promise(resolve => setTimeout(resolve, ms))
      running--
      if (ms === 1) throw new Error('no')
      return ms * 10
    })
    expect(answers).toEqual([{ value: 30 }, { error: new Error('no') }, { value: 20 }])
    expect(most).toBe(2)
  })
})
