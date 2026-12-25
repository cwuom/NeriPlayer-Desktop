import { describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import type { ModSourceSpec } from '@/modules/mods/types'
import { isServerCover } from '@/utils/cover/serverCover'
import { SongRefused } from '../answers'
import {
  albumRoute, artistRoute, joinItems, joinSections, NO_ITEMS, playlistGroups, playlistRoute, sectionRoute, targetOfAlbum, targetOfArtist,
  targetOfPlaylist, targetRoute, typeOfKind, type ModPlaylist, type ModSection,
} from '../collections'
import { modFavoriteInput, modFavoriteTarget } from '../favorites'
import { commonLevel, QUALITIES } from '../levels'
import { linkOwners, plainUrl, urlInText } from '../links'
import { contentOwnerOf, isSignedIn, loginStateOf, offers, sourceNameOf } from '../offers'
import { disabledReason, playableSongs, playOrExplain, toneColor } from '../playable'
import { QualityChoice, readQuality, usualQuality } from '../qualityChoice'
import { steppingDown } from '../stepDown'
import { NoAddress, PlaylistOnly } from '../stream'

const source = (over: Partial<ModSourceSpec> = {}): ModSourceSpec => ({
  name: '示例', icon: null, qualities: [], methods: ['open', 'search'], levels: [], kinds: [], tags: [], linkHosts: [], login: null, ...over,
})
const playlist = (over: Partial<ModPlaylist> = {}): ModPlaylist => ({
  modId: 'com.example.a', id: '1', title: '一', description: '说明', coverUrl: 'https://a.example/1.jpg#neri-mod=com.example.a', songCount: 3,
  editable: true, creator: '', playCount: null, saved: null, group: '', ...over,
})

describe('collections of a source', () => {
  it('joins pages without repeating anything', () => {
    const [one, two] = [playlist(), playlist({ id: '2' })]
    expect(joinItems({ ...NO_ITEMS, playlists: [one] }, { ...NO_ITEMS, playlists: [one, two] }).playlists).toEqual([one, two])
    const section = (id: string, playlists: ModPlaylist[]): ModSection => ({ id, title: id, type: 'playlists', items: { ...NO_ITEMS, playlists }, more: false })
    const joined = joinSections([section('a', [one])], [section('a', [two]), section('b', [one])])
    expect(joined.map(({ id, items }) => [id, items.playlists.length])).toEqual([['a', 2], ['b', 1]])
  })

  it('puts the ungrouped playlists first and reads the kind from either field', () => {
    const groups = playlistGroups([playlist({ group: '别人的' }), playlist({ id: '2' })])
    expect(groups.map(({ group, playlists }) => [group, playlists[0].id])).toEqual([['', '2'], ['别人的', '1']])
    expect([{ id: 'albums', type: null }, { id: 'hot', type: null }, { id: 'hot', type: 'artists' }].map(kind => typeOfKind({ ...kind, title: null })))
      .toEqual(['albums', 'songs', 'artists'])
  })

  it('writes what a page needs into the address, without the mark on covers', () => {
    const route = playlistRoute(playlist())
    expect(route).toMatchObject({ name: 'mod-collection', params: { modId: 'com.example.a', kind: 'playlist', id: '1' } })
    expect(route.state.subject).toMatchObject({ title: '一', editable: true, coverUrl: 'https://a.example/1.jpg' })
    const album = { modId: 'm', id: '2', title: '辑', artist: '人', artists: [], coverUrl: '', description: '', songCount: null, date: '', badges: [] }
    const artist = { modId: 'm', id: '3', name: '人', coverUrl: '', detail: '' }
    expect(albumRoute(album).state.subject.artist).toBe('人')
    expect(artistRoute(artist).state.subject.name).toBe('人')
    expect(sectionRoute('m', { id: 's', title: '新歌', type: 'songs', items: NO_ITEMS, more: true }).params.kind).toBe('section')
    expect(targetRoute(targetOfPlaylist(playlist())).state.subject.editable).toBe(false)
    expect(targetRoute(targetOfAlbum(album)).state.subject.artist).toBe('人')
    expect(targetRoute(targetOfArtist(artist)).state.subject.name).toBe('人')
  })

  it('finds its way back from the favorites of the app', () => {
    const target = targetOfPlaylist(playlist())
    const { source: from, browseId, name, coverUrl, trackCount, subtitle = '' } = modFavoriteInput(target)
    expect(from).toBe('mod-playlist:com.example.a')
    expect(modFavoriteTarget({ source: from, browseId, name, coverUrl, trackCount, subtitle })).toEqual(target)
    expect(modFavoriteTarget({ source: 'netease', browseId: '1', name, coverUrl, trackCount, subtitle })).toBeNull()
    expect(modFavoriteTarget({ source: from, browseId: '', name, coverUrl, trackCount, subtitle })).toBeNull()
  })
})

describe('what a source offers', () => {
  const login = { hint: '', form: true, qr: false, web: null, fields: [] }
  it('needs the permission and a running mod', () => {
    const mod = modOf({ allowed: ['source'], contributions: { source: source() } })
    expect(offers(mod, 'search')).toBe(true)
    expect([offers(mod, 'like'), offers({ ...mod, running: false }, 'search'), offers({ ...mod, allowed: [] }, 'search'), offers(null, 'search')])
      .toEqual([false, false, false, false])
    expect(sourceNameOf(mod)).toBe('示例')
    expect(sourceNameOf(modOf())).toBe('Test')
  })

  it('knows whether the account still works', () => {
    const mod = modOf({ allowed: ['source', 'account'], contributions: { source: source({ login }) } })
    const signedIn = { ...mod, accountName: '小满' }
    expect([mod, signedIn, { ...signedIn, accountExpired: true }, { ...mod, allowed: [] }].map(loginStateOf)).toEqual(['missing', 'ready', 'expired', 'ready'])
    expect([mod, signedIn, { ...signedIn, accountExpired: true }, modOf()].map(isSignedIn)).toEqual([false, true, false, true])
    expect(contentOwnerOf(signedIn)).not.toBe(contentOwnerOf(mod))
  })

  it('claims links of its own sites only', () => {
    const mod = modOf({ allowed: ['source'], contributions: { source: source({ linkHosts: ['*', '*.example.com'] }) } })
    const owners = (text: string) => linkOwners([mod], plainUrl(text)!).length
    expect([owners('https://m.example.com/1'), owners('https://other.test/1'), owners('https://music.163.com/song?id=1')]).toEqual([1, 0, 0])
    const ported = modOf({ allowed: ['source'], contributions: { source: source({ linkHosts: ['m.example.com:8080', 'm.example.com:80'] }) } })
    expect(['http://m.example.com:8080/', 'http://m.example.com/', 'https://m.example.com/'].map(text => linkOwners([ported], plainUrl(text)!).length))
      .toEqual([1, 1, 0])
    expect(linkOwners([modOf({ allowed: ['source'] })], plainUrl('https://m.example.com/')!)).toEqual([])
    expect(urlInText('听听看《歌》https://m.example.com/s/1，很好听')?.href).toBe('https://m.example.com/s/1')
    for (const wrong of ['https://me:secret@m.example.com', 'file:///etc/hosts', 'x', `https://a.example/${'x'.repeat(2_100)}`]) expect(plainUrl(wrong)).toBeNull()
    expect(urlInText('没有网址')).toBeNull()
  })
})

describe('songs that cannot play', () => {
  it('stay out of the queue', () => {
    const song = { id: 'mod:1', title: '', artist: '', album: '', durationMs: 0, coverUrl: '', audioUrl: '', source: 'mod' }
    const list = [song, { ...song, id: 'mod:2', modInfo: { disabled: '地区限制' } }]
    expect(disabledReason(list[1])).toBe('地区限制')
    expect(playableSongs(list)).toEqual([song])
    const fine = [song]
    expect(playableSongs(fine)).toBe(fine)
    const [explain, play] = [vi.fn(), vi.fn()]
    playOrExplain(list, list[1], explain, play)
    expect([explain.mock.calls, play.mock.calls]).toEqual([[['地区限制']], []])
    playOrExplain(list, song, explain, play)
    expect(play.mock.calls).toEqual([[[song], 'mod:1', undefined]])
    playOrExplain(list, { ...song, playlistKey: 'k1' }, explain, play)
    expect(play.mock.calls[1].slice(1)).toEqual(['mod:1', 'k1'])
    expect([toneColor('danger'), toneColor('nonsense'), toneColor(undefined)]).toEqual(['var(--md-error)', 'var(--md-on-surface-variant)', 'var(--md-on-surface-variant)'])
  })

  it('do not turn their covers into server covers', () => {
    expect(isServerCover('https://a.example/1.jpg#neri-mod=com.example.a')).toBe(false)
  })
})

describe('the quality a mod chooses', () => {
  const settings = { neteaseQuality: 'exhigh', qqMusicQuality: 'standard', biliQuality: 'high', youtubeQuality: 'high' }
  it('applies to that song until the user changes the setting', () => {
    const choice = new QualityChoice()
    choice.keep('netease:1', 'netease', settings, readQuality('hires'))
    expect(choice.apply('netease:1', settings).neteaseQuality).toBe('hires')
    expect(choice.apply('netease:2', settings)).toBe(settings)
    const changed = { ...settings, neteaseQuality: 'lossless' }
    expect(choice.apply('netease:1', changed)).toBe(changed)
    choice.keep('netease:1', 'netease', settings, readQuality('high'))
    expect(choice.apply('netease:1', settings)).toBe(settings)
    choice.keep('netease:1', 'netease', settings, readQuality('standard'))
    expect(choice.apply('netease:1', settings)).toMatchObject({ neteaseQuality: 'standard', biliQuality: 'low', youtubeQuality: 'low' })
    choice.forget()
    expect(choice.apply('netease:1', settings)).toBe(settings)
    expect(() => readQuality('best')).toThrow()
  })

  it('maps the steps of the other platforms', () => {
    expect(['youtube', 'bilibili', 'netease', 'qq'].map(from => usualQuality(from, { ...settings, youtubeQuality: 'low', biliQuality: 'dolby' }).id))
      .toEqual(['standard', 'hires', 'high', 'standard'])
    expect(['high', 'lossless'].map(qqMusicQuality => usualQuality('qq', { ...settings, qqMusicQuality }).id)).toEqual(['high', 'lossless'])
  })

  it('reaches the setting QQ Music really uses', () => {
    const choice = new QualityChoice()
    const lossless = { ...settings, qqMusicQuality: 'lossless' }
    const chosen = (id: string) => {
      choice.keep('qq:1', 'qq', lossless, readQuality(id))
      return choice.apply('qq:1', lossless).qqMusicQuality
    }
    expect(['standard', 'high', 'lossless', 'hires'].map(chosen)).toEqual(['standard', 'high', 'lossless', 'lossless'])
    // 用户自己换了 QQ 音乐的音质，听用户的
    choice.keep('qq:1', 'qq', lossless, readQuality('standard'))
    expect(choice.apply('qq:1', { ...lossless, qqMusicQuality: 'high' }).qqMusicQuality).toBe('high')
  })
})

describe('stepping down', () => {
  const levels = [...QUALITIES].reverse().map(commonLevel)
  it('tries the next step only when this one is missing', async () => {
    const tried: string[] = []
    const got = await steppingDown(levels, async ({ id }) => {
      tried.push(id)
      if (id !== 'high') throw new NoAddress()
      return id
    })
    expect([got, tried]).toEqual(['high', ['hires', 'lossless', 'high']])
    await expect(steppingDown(levels, async () => { throw new PlaylistOnly() })).rejects.toBeInstanceOf(PlaylistOnly)
    await expect(steppingDown(levels, async () => { throw new TypeError('x') })).rejects.toBeInstanceOf(TypeError)
    await expect(steppingDown([], async () => 1)).rejects.toBeInstanceOf(NoAddress)
  })

  it('reports the first reason and does not wait forever', async () => {
    const first = new SongRefused('vip', '需要会员', null)
    let asked = 0
    const slow = steppingDown(levels, async () => { asked++; throw asked === 1 ? first : new NoAddress() }, () => asked * 15_000)
    await expect(slow).rejects.toBe(first)
    expect(asked).toBeLessThanOrEqual(2)
  })
})
