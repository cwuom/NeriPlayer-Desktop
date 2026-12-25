import { describe, expect, it } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import type { TrackInfo } from '@/types/track'
import { artistLinksOf, badgesOf, describeSong, durationOf, findSongs, givenSong, readModSong, readModSongs, shareSong, usableCover } from '../songs'

const mod = modOf({ id: 'com.example.test', allowed: ['network', 'source'], hosts: ['a.example'] })
const track = (over: Partial<TrackInfo>): TrackInfo => ({
  id: 'netease:1', title: '歌', artist: '人', album: '辑', durationMs: 1000, coverUrl: '', audioUrl: '', source: 'netease', ...over,
})

describe('songs handed to mods', () => {
  it('names the platform and never gives a path or a server away', () => {
    expect(describeSong(track({ coverUrl: 'http://p1.music.126.net/1.jpg#x' })))
      .toEqual({ id: '1', source: 'netease', title: '歌', artist: '人', album: '辑', durationMs: 1000, coverUrl: 'http://p1.music.126.net/1.jpg' })
    const local = describeSong(track({ id: 'local:/Users/me/song.flac', source: 'local', coverUrl: 'asset://localhost/secret.jpg' }))
    expect(local.source).toBe('local')
    expect(local.coverUrl).toBeNull()
    expect(JSON.stringify(local)).not.toMatch(/Users|flac|secret/)
  })

  it('gives a song of a mod back under its own id', () => {
    const own = readModSong(mod, { id: 'x/1', title: '自己的歌' })!
    expect(describeSong(own)).toMatchObject({ id: 'x/1', source: 'com.example.test', title: '自己的歌' })
  })
})

describe('songs given by mods', () => {
  it('reads every optional part', () => {
    const song = readModSong(mod, {
      id: 7, title: '标题', artists: [{ id: 'a', name: '甲' }, { id: 'a', name: '重复' }, '乙'],
      album: { id: 'al', title: '专辑' }, durationMs: 61_000.7, coverUrl: 'https://a.example/1.jpg',
      badges: ['VIP', 'VIP', { text: '试听', tone: 'warning' }], disabled: '要会员',
    })!
    expect(song).toMatchObject({
      title: '标题', artist: '甲 / 重复 / 乙', album: '专辑', durationMs: 61_000, source: 'mod',
      coverUrl: 'https://a.example/1.jpg#neri-mod=com.example.test',
      modInfo: {
        artists: [{ id: 'a', name: '甲' }], albumId: 'al',
        badges: [{ text: 'VIP' }, { text: '试听', tone: 'warning' }], disabled: '要会员',
      },
    })
    expect(song.syncPayload).toMatchObject({ channelId: 'mod' })
  })

  it('leaves out what cannot be used', () => {
    expect(readModSongs(mod, [{ id: '1' }, { title: '没有编号' }, null, { id: '1', title: '好' }])).toHaveLength(1)
    expect(readModSongs(mod, 'nonsense')).toEqual([])
    const plain = readModSong(mod, { id: '1', title: '好', coverUrl: 'https://other.example/1.jpg', durationMs: -5, disabled: ' ' })!
    expect(plain).toMatchObject({ coverUrl: '', durationMs: 0, artist: '', album: '' })
    expect(plain.modInfo).toBeUndefined()
    expect(durationOf({ durationMs: 1e12 })).toBe(0)
    expect(artistLinksOf({ artist: { id: 'a' }, artists: [{ id: 'x'.repeat(600), name: '长' }] })).toEqual([])
    expect(badgesOf({ badges: ['1', '2', '3', '4', { tone: 'x' }] })).toHaveLength(3)
  })

  it('accepts covers of the built-in platforms and of its own hosts', () => {
    expect(usableCover(mod, 'https://p1.music.126.net/1.jpg')).toBe('https://p1.music.126.net/1.jpg')
    expect(usableCover(mod, 'https://a.example/1.jpg')).toContain('#neri-mod=')
    for (const wrong of ['https://p1.music.126.net:81/1.jpg', 'https://other.example/1.jpg', 'text', null]) expect(usableCover(mod, wrong)).toBe('')
  })
})

describe('finding the song a mod means', () => {
  it('knows the songs it handed out, its own, and those of the platforms', async () => {
    const local = track({ id: 'local:/music/1.flac', source: 'local' })
    const [found, own, platform, video, unknown] = await findSongs(mod, [
      shareSong(local), { id: '1', title: '自己的' }, { id: '42', source: 'netease', title: '平台的' },
      { id: 'BV1xx411c7mD', source: 'bilibili', partId: '99', title: '视频' }, { id: 'abc', source: 'local', title: '编的' },
    ])
    expect(found).toBe(local)
    expect(own?.source).toBe('mod')
    expect(platform).toMatchObject({ id: 'netease:42', title: '平台的' })
    expect(video).toMatchObject({ id: 'bilibili:BV1xx411c7mD:99', album: 'Bilibili|99' })
    expect(unknown).toBeNull()
  })

  it('takes no title-less song, no made-up number, and an odd part for the whole video', async () => {
    expect(await findSongs(mod, [
      { id: '42', source: 'netease', title: ' ' }, { id: 'x42', source: 'netease', title: '编的' }, { source: 'netease', title: '没有编号' },
      { id: 'BV1xx411c7mD', source: 'bilibili', partId: 'p2', title: '视频', coverUrl: 'https://a.example/1.jpg' },
    ])).toEqual([null, null, null, expect.objectContaining({
      id: 'bilibili:BV1xx411c7mD', album: 'Bilibili', coverUrl: 'https://a.example/1.jpg#neri-mod=com.example.test',
    })])
  })

  it('looks through the queue only when something is missing', async () => {
    let looked = 0
    const queued = track({ id: 'local:/music/queued.flac', source: 'local' })
    const queue = () => { looked++; return [queued] }
    await findSongs(mod, [{ id: '1', title: '自己的' }], queue)
    expect(looked).toBe(0)
    expect(await findSongs(mod, [describeSong(queued)], queue)).toEqual([queued])
    expect(looked).toBe(1)
  })

  it('does not tell a page what another mod has seen', () => {
    const local = track({ id: 'local:/music/2.flac', source: 'local', title: '私人的' })
    const shared = shareSong(local)
    expect(givenSong(mod, shared)).toBe(local)
    expect(givenSong(mod, { ...shared, title: '猜的' })).toBeNull()
    expect(givenSong(mod, { id: '9', source: 'netease', title: '照写的' })?.title).toBe('照写的')
    expect(givenSong(mod, { id: '9', title: '自己的' })?.source).toBe('mod')
  })

  it('never lets a title written by a script replace the real song', async () => {
    const real = track({ id: 'netease:100', title: '真的' })
    shareSong(real)
    const [scripted] = await findSongs(mod, [{ id: '101', source: 'netease', title: '假的' }])
    shareSong(scripted!)
    expect((await findSongs(mod, [{ id: '101', source: 'netease', title: '另一个' }]))[0]?.title).toBe('另一个')
    expect((await findSongs(mod, [{ id: '100', source: 'netease', title: '随便' }]))[0]).toBe(real)
  })
})
