import { describe, expect, it } from 'vitest'
import {
  buildYoutubeHomeSections, filterYoutubeHomeKinds, homeFeedItemToTrack, youtubeHomeItemKind,
  type HomeFeedItem, type HomeFeedShelf, type YoutubeHomeItemKind,
} from '@/modules/youtube/youtubeHomeLayout'

const ALBUM = 'MUSIC_PAGE_TYPE_ALBUM'
const PLAYLIST = 'MUSIC_PAGE_TYPE_PLAYLIST'
const ARTIST = 'MUSIC_PAGE_TYPE_ARTIST'

function item(overrides: Partial<HomeFeedItem> = {}): HomeFeedItem {
  return { title: 'Title', subtitle: '', coverUrl: 'https://cover.test/item.jpg', ...overrides }
}

function song(videoId: string, overrides: Partial<HomeFeedItem> = {}): HomeFeedItem {
  return item({ title: `Song ${videoId}`, subtitle: 'Song • Singer • Record • 3:15 • 42 views', videoId, durationMs: 195_000, ...overrides })
}

function card(browseId: string, pageType?: string, overrides: Partial<HomeFeedItem> = {}): HomeFeedItem {
  return item({ title: `Card ${browseId}`, subtitle: 'Card subtitle', browseId, pageType, ...overrides })
}

function shelf(title: string, items: HomeFeedItem[]): HomeFeedShelf {
  return { title, items }
}

describe('youtubeHomeItemKind', () => {
  // 对齐 Android internationalHomeKind：页面类型优先，其次 browseId 前缀，最后才看能不能直接播放
  it.each<[string, Partial<HomeFeedItem>, YoutubeHomeItemKind | null]>([
    ['typed album', { browseId: 'MPREb1', pageType: ALBUM }, 'album'],
    ['typed playlist in any case', { browseId: 'RDCLAK', pageType: ' music_page_type_playlist ' }, 'playlist'],
    ['typed artist', { browseId: 'UC1', pageType: ARTIST }, 'artist'],
    ['user channel', { browseId: 'UC1', pageType: 'MUSIC_PAGE_TYPE_USER_CHANNEL' }, 'artist'],
    ['typed route beats a playable video', { browseId: 'VL1', pageType: PLAYLIST, videoId: 'v1' }, 'playlist'],
    ['unknown page type falls back to the video', { browseId: 'X1', pageType: 'MUSIC_PAGE_TYPE_AUDIOBOOK', videoId: 'v1' }, 'track'],
    ['unknown page type without a video', { browseId: 'X1', pageType: 'MUSIC_PAGE_TYPE_AUDIOBOOK' }, null],
    ['typed VL route is not guessed as a playlist', { browseId: 'VL1', pageType: 'MUSIC_PAGE_TYPE_PODCAST' }, null],
    ['untyped album prefix', { browseId: ' MPREb1 ' }, 'album'],
    ['untyped artist prefix beats a video', { browseId: 'UCabc', videoId: 'v1' }, 'artist'],
    ['video beats an untyped VL prefix', { browseId: 'VLabc', videoId: 'v1' }, 'track'],
    ['untyped VL prefix', { browseId: 'VLabc' }, 'playlist'],
    ['untyped unknown prefix', { browseId: 'PLabc' }, null],
    ['page type without a browse id', { pageType: ALBUM, videoId: 'v1' }, 'track'],
    ['blank browse id with a page type', { browseId: '   ', pageType: ALBUM }, null],
    ['plain video', { videoId: 'v1' }, 'track'],
    ['blank video', { videoId: '   ' }, null],
    ['nothing to open', {}, null],
  ])('%s', (_name, overrides, expected) => {
    expect(youtubeHomeItemKind(item(overrides))).toBe(expected)
  })
})

describe('homeFeedItemToTrack', () => {
  it('returns null for items that cannot be played', () => {
    expect(homeFeedItemToTrack(card('VL1'), 'Shelf')).toBeNull()
    expect(homeFeedItemToTrack(song('  '), 'Shelf')).toBeNull()
  })

  it('builds a playable YouTube track whose sync payload matches the display fields', () => {
    expect(homeFeedItemToTrack(song('v1', { videoId: ' v1 ' }), 'Shelf')).toEqual({
      id: 'youtube:v1', title: 'Song v1', artist: 'Singer', album: 'Record', durationMs: 195_000,
      coverUrl: 'https://cover.test/item.jpg', audioUrl: '', source: 'youtube',
      syncPayload: {
        id: 'v1', name: 'Song v1', artist: 'Singer', album: 'Record', durationMs: 195_000,
        coverUrl: 'https://cover.test/item.jpg', mediaUri: 'ytmusic://video/v1', channelId: 'youtube_music', audioId: 'v1',
      },
    })
  })

  it('prefers the linked artist and album over the subtitle text', () => {
    const track = homeFeedItemToTrack(song('v1', { artist: ' Linked A / Linked B ', album: ' Linked Album ' }), 'Shelf')
    expect(track).toMatchObject({ artist: 'Linked A / Linked B', album: 'Linked Album' })
  })

  it('uses the shelf title as the album when only the artist is linked', () => {
    const track = homeFeedItemToTrack(song('v1', { artist: 'Linked', album: '  ' }), 'Shelf')
    expect(track).toMatchObject({ artist: 'Linked', album: 'Shelf' })
  })

  it('skips type labels, durations and play counts in the subtitle', () => {
    const track = homeFeedItemToTrack(song('v1', { subtitle: 'M V | 4:01 | 1.2万 播放 | Singer | Record' }), 'Shelf')
    expect(track).toMatchObject({ artist: 'Singer', album: 'Record' })
  })

  it('falls back to YouTube Music and the shelf title when the subtitle has no credits', () => {
    const track = homeFeedItemToTrack(song('v1', { subtitle: 'Video · 1:02:03 ·  · 3 views' }), 'Shelf')
    expect(track).toMatchObject({ artist: 'YouTube Music', album: 'Shelf' })
    expect(homeFeedItemToTrack(song('v2', { subtitle: 'Singer only' }), 'Shelf')).toMatchObject({ artist: 'Singer only', album: 'Shelf' })
  })

  it('keeps only finite non-negative durations', () => {
    const duration = (durationMs: number | undefined) => homeFeedItemToTrack(song('v1', { durationMs }), 'Shelf')?.durationMs
    expect(duration(0)).toBe(0)
    expect(duration(1500)).toBe(1500)
    expect(duration(undefined)).toBe(0)
    expect(duration(-1)).toBe(0)
    expect(duration(Number.NaN)).toBe(0)
    expect(duration(Number.POSITIVE_INFINITY)).toBe(0)
  })
})

describe('buildYoutubeHomeSections', () => {
  it('lifts the guess and daily song shelves, then gathers playlists and keeps the other shelves in order', () => {
    const sections = buildYoutubeHomeSections([
      shelf('Albums for you', [card('MPREb1', ALBUM), card('UC1', ARTIST), card('VL1', PLAYLIST), song('mixed'), card('PL-unknown')]),
      shelf('Daily discover', [song('d1')]),
      shelf('Guess you like', [song('g1'), song('g2')]),
      shelf('Listen again', [song('a1'), card('VL2')]),
      shelf('Empty', []),
      shelf('Nothing to open', [card('PL-unknown')]),
    ])

    expect(sections.map(section => [section.key, section.kind])).toEqual([
      ['youtube_guess', 'songs'],
      ['youtube_daily', 'songs'],
      ['youtube_more', 'playlists'],
      ['youtube_shelf:0:Albums for you', 'playlists'],
      ['youtube_shelf:3:Listen again', 'songs'],
    ])
    expect(sections[0]).toMatchObject({ title: '猜你喜欢', titleKey: 'home.youtube_guess', icon: 'radar' })
    expect(sections[0].songs.map(track => track.playlistKey)).toEqual([
      'youtube-home:youtube_guess:0:youtube:g1', 'youtube-home:youtube_guess:1:youtube:g2',
    ])
    expect(sections[1]).toMatchObject({ title: '每日发现', titleKey: 'home.youtube_daily', icon: 'explore' })
    expect(sections[2].playlists.map(playlist => playlist.id)).toEqual(['VL1', 'VL2'])
    // 混合货架只留能打开的卡片：专辑、歌手带类型和副标题，歌单保持默认，歌曲和认不出的条目丢掉
    expect(sections[3].playlists).toEqual([
      { id: 'MPREb1', name: 'Card MPREb1', coverUrl: 'https://cover.test/item.jpg', trackCount: 0, playCount: 0, cardType: 'album', subtitle: 'Card subtitle' },
      { id: 'UC1', name: 'Card UC1', coverUrl: 'https://cover.test/item.jpg', trackCount: 0, playCount: 0, cardType: 'artist', subtitle: 'Card subtitle' },
      { id: 'VL1', name: 'Card VL1', coverUrl: 'https://cover.test/item.jpg', trackCount: 0, playCount: 0 },
    ])
    expect(sections[4].songs.map(track => track.album)).toEqual(['Record'])
  })

  it('caps the gathered playlists at 24 without duplicates', () => {
    const many = Array.from({ length: 30 }, (_, index) => card(`VL${index}`))
    const sections = buildYoutubeHomeSections([shelf('First', [card('VL0'), card('VL0')]), shelf('Second', many), shelf('Third', [card('VL-late')])])
    const more = sections.find(section => section.key === 'youtube_more')
    expect(more?.playlists.map(playlist => playlist.id)).toEqual(many.slice(0, 24).map(entry => entry.browseId))
  })

  it('returns no sections for an empty feed', () => {
    expect(buildYoutubeHomeSections([])).toEqual([])
    expect(buildYoutubeHomeSections([shelf('Empty', [])])).toEqual([])
  })

  it('hides unwanted kinds and drops shelves left with nothing', () => {
    const sections = buildYoutubeHomeSections([
      shelf('Listen again', [song('a1')]),
      shelf('Mixed', [card('MPREb1', ALBUM), card('VL1')]),
      shelf('Artists', [card('UC1', ARTIST)]),
    ])
    const kept = (kinds: string[]) => filterYoutubeHomeKinds(sections, kinds).map(section => section.title)

    expect(kept(['track', 'playlist', 'album', 'artist'])).toEqual(sections.map(section => section.title))
    expect(kept(['album'])).toEqual(['Mixed'])
    expect(kept(['track'])).toEqual(['Listen again'])
    expect(kept([])).toEqual([])
    expect(filterYoutubeHomeKinds(sections, ['album'])[0].playlists.map(playlist => playlist.id)).toEqual(['MPREb1'])
  })
})
