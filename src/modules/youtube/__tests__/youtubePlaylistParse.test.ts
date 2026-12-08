import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import {
  extractTrackVideoId,
  isYouTubePlaylistConfirmedEmpty,
  isYouTubePlaylistIncomplete,
  parseYouTubeHomeFeed,
  parseYouTubeLibraryPlaylists,
  parseYouTubePlaylistMeta,
  parseYouTubePlaylistTrackCount,
  parseYouTubePlaylistTracks,
} from '@/modules/youtube/youtubePlaylistParse'

// 库内歌单：grid + twoRow
const libraryRoot = {
  contents: {
    singleColumnBrowseResultsRenderer: {
      tabs: [{
        tabRenderer: {
          content: {
            sectionListRenderer: {
              contents: [{
                gridRenderer: {
                  items: [{
                    musicTwoRowItemRenderer: {
                      title: { runs: [{ text: 'My Playlist' }] },
                      subtitle: { runs: [{ text: '12 songs' }] },
                      navigationEndpoint: {
                        browseEndpoint: {
                          browseId: 'VLplaylist1',
                          browseEndpointContextSupportedConfigs: {
                            browseEndpointContextMusicConfig: {
                              pageType: 'MUSIC_PAGE_TYPE_PLAYLIST',
                            },
                          },
                        },
                      },
                      thumbnailRenderer: {
                        musicThumbnailRenderer: {
                          thumbnail: {
                            thumbnails: [{ url: 'https://img/cover.jpg' }],
                          },
                        },
                      },
                    },
                  }],
                },
              }],
            },
          },
        },
      }],
    },
  },
}

// 歌单详情：secondaryContents + playlistItemData videoId
const detailRoot = {
  header: {
    musicDetailHeaderRenderer: {
      title: { runs: [{ text: 'Detail PL' }] },
      subtitle: { runs: [{ text: 'Album - 2024' }] },
      thumbnail: {
        croppedSquareThumbnailRenderer: {
          thumbnail: { thumbnails: [{ url: 'https://img/pl.jpg' }] },
        },
      },
    },
  },
  contents: {
    twoColumnBrowseResultsRenderer: {
      secondaryContents: {
        sectionListRenderer: {
          contents: [{
            musicPlaylistShelfRenderer: {
              contents: [{
                musicResponsiveListItemRenderer: {
                  playlistItemData: { videoId: 'vid001' },
                  flexColumns: [
                    {
                      musicResponsiveListItemFlexColumnRenderer: {
                        text: { runs: [{ text: 'Song A' }] },
                      },
                    },
                    {
                      musicResponsiveListItemFlexColumnRenderer: {
                        text: { runs: [{ text: 'Artist A' }] },
                      },
                    },
                  ],
                  fixedColumns: [{
                    musicResponsiveListItemFixedColumnRenderer: {
                      text: { runs: [{ text: '3:21' }] },
                    },
                  }],
                  thumbnail: {
                    musicThumbnailRenderer: {
                      thumbnail: { thumbnails: [{ url: 'https://img/track.jpg' }] },
                    },
                  },
                },
              }],
            },
          }],
        },
      },
    },
  },
}

// 新版 YTM: header 在 twoColumn tabs section 的 musicResponsiveHeaderRenderer 中
const responsiveHeaderRoot = {
  contents: {
    twoColumnBrowseResultsRenderer: {
      tabs: [{
        tabRenderer: {
          content: {
            sectionListRenderer: {
              contents: [{
                musicResponsiveHeaderRenderer: {
                  title: { runs: [{ text: 'Responsive PL' }] },
                  subtitle: { runs: [{ text: '12 songs' }] },
                  thumbnail: {
                    musicThumbnailRenderer: {
                      thumbnail: { thumbnails: [{ url: 'https://img/responsive-cover.jpg' }] },
                    },
                  },
                },
              }],
            },
          },
        },
      }],
      secondaryContents: {
        sectionListRenderer: {
          contents: [{
            musicPlaylistShelfRenderer: {
              contents: [{
                musicResponsiveListItemRenderer: {
                  playlistItemData: { videoId: 'vid-r1' },
                  flexColumns: [
                    { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: 'R1' }] } } },
                    { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: 'A1' }] } } },
                  ],
                  fixedColumns: [{
                    musicResponsiveListItemFixedColumnRenderer: {
                      text: { runs: [{ text: '1:00' }] },
                    },
                  }],
                  thumbnail: {
                    musicThumbnailRenderer: {
                      thumbnail: { thumbnails: [{ url: 'https://img/t1.jpg' }] },
                    },
                  },
                },
              }],
            },
          }],
        },
      },
    },
  },
}

// 曲目行：专辑页的行没有 thumbnail，歌手列可能为空，第三列是播放量
function albumTrackRow(videoId: string, title: string, options: { artist?: string; thumbnailUrl?: string; thirdColumn?: string } = {}) {
  return {
    musicResponsiveListItemRenderer: {
      playlistItemData: { videoId },
      flexColumns: [
        { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: title }] } } },
        { musicResponsiveListItemFlexColumnRenderer: { text: options.artist ? { runs: [{ text: options.artist }] } : {} } },
        { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: options.thirdColumn ?? '1M plays' }] } } },
      ],
      fixedColumns: [{ musicResponsiveListItemFixedColumnRenderer: { text: { runs: [{ text: '3:20' }] } } }],
      ...(options.thumbnailUrl
        ? { thumbnail: { musicThumbnailRenderer: { thumbnail: { thumbnails: [{ url: options.thumbnailUrl }] } } } }
        : {}),
    },
  }
}

// 按 MPREb_ 专辑页的真实响应裁剪：页头在 tabs 里，曲目在 secondaryContents 的 musicShelfRenderer
function albumDetailRoot(options: { playlistId: string; urlCanonical?: string; rows: unknown[] }) {
  return {
    ...(options.urlCanonical
      ? { microformat: { microformatDataRenderer: { urlCanonical: options.urlCanonical } } }
      : {}),
    contents: {
      twoColumnBrowseResultsRenderer: {
        tabs: [{
          tabRenderer: {
            content: {
              sectionListRenderer: {
                contents: [{
                  musicResponsiveHeaderRenderer: {
                    title: { runs: [{ text: 'ROSE' }] },
                    subtitle: { runs: [{ text: 'Album' }, { text: ' • ' }, { text: '2026' }] },
                    straplineTextOne: { runs: [{ text: 'The Rose' }] },
                    thumbnail: {
                      musicThumbnailRenderer: {
                        thumbnail: {
                          thumbnails: [
                            { url: 'https://yt3.googleusercontent.com/album-art=w60-h60-l90-rj' },
                            { url: 'https://yt3.googleusercontent.com/album-art=w544-h544-l90-rj' },
                          ],
                        },
                      },
                    },
                    buttons: [{
                      musicPlayButtonRenderer: {
                        playNavigationEndpoint: {
                          watchPlaylistEndpoint: { playlistId: options.playlistId },
                        },
                      },
                    }],
                  },
                }],
              },
            },
          },
        }],
        secondaryContents: {
          sectionListRenderer: {
            contents: [{ musicShelfRenderer: { contents: options.rows } }],
          },
        },
      },
    },
  }
}

const ALBUM_COVER = 'https://yt3.googleusercontent.com/album-art=w226-h226'

describe('extractTrackVideoId', () => {
  it('reads the videoId from playlistItemData', () => {
    expect(
      extractTrackVideoId({
        playlistItemData: { videoId: 'abc123' },
      }),
    ).toBe('abc123')
  })

  it('reads the videoId from the thumbnail overlay play button', () => {
    expect(
      extractTrackVideoId({
        overlay: {
          musicItemThumbnailOverlayRenderer: {
            content: {
              musicPlayButtonRenderer: {
                playNavigationEndpoint: {
                  watchEndpoint: { videoId: 'fromOverlay' },
                },
              },
            },
          },
        },
      }),
    ).toBe('fromOverlay')
  })
})

function libraryWithSubtitle(subtitle: string) {
  const root = structuredClone(libraryRoot)
  root.contents.singleColumnBrowseResultsRenderer.tabs[0].tabRenderer.content.sectionListRenderer.contents[0]
    .gridRenderer.items[0].musicTwoRowItemRenderer.subtitle = { runs: [{ text: subtitle }] }
  return root
}

describe('parseYouTubeLibraryPlaylists', () => {
  it('parses grid twoRow playlist items', () => {
    const playlists = parseYouTubeLibraryPlaylists(libraryRoot)
    expect(playlists.length).toBe(1)
    expect(playlists[0].id).toBe('VLplaylist1')
    expect(playlists[0].name).toBe('My Playlist')
    expect(playlists[0].trackCount).toBe(12)
    expect(playlists[0].coverUrl).toBe('https://img/cover.jpg')
  })

  it('reads a track count only from a number followed by a track unit', () => {
    const cases: Array<[string, number]> = [
      ['Playlist • 1,234 songs', 1234],
      ['播放列表 • 12 首歌曲', 12],
      ['12首歌', 12],
      ['アルバム • 9曲', 9],
      ['Podcast • 3 episodes', 3],
      ['80 videos', 80],
      ['1 track', 1],
      // 年份和发布时间不是曲目数，认不出就留空，不能显示成 2024 首
      ['Playlist • 2024', 0],
      ['Updated 3 days ago', 0],
      ['Auto playlist', 0],
    ]
    for (const [subtitle, count] of cases) {
      expect(parseYouTubeLibraryPlaylists(libraryWithSubtitle(subtitle))[0].trackCount, subtitle).toBe(count)
    }
  })
})

describe('playlist detail parsing', () => {
  it('reads meta from the legacy musicDetailHeaderRenderer', () => {
    const meta = parseYouTubePlaylistMeta(detailRoot)
    expect(meta.playlistName).toBe('Detail PL')
    expect(meta.coverUrl).toBe('https://img/pl.jpg')
  })

  it('parses tracks from secondaryContents with playlistItemData videoIds', () => {
    const tracks = parseYouTubePlaylistTracks(detailRoot)
    expect(tracks.length).toBe(1)
    expect(tracks[0].id).toBe('youtube:vid001')
    expect(tracks[0].title).toBe('Song A')
    expect(tracks[0].artist).toBe('Artist A')
    expect(tracks[0].durationMs).toBe((3 * 60 + 21) * 1000)
    expect(tracks[0].syncPayload?.audioId).toBe('vid001')
  })

  it('reads meta from a musicResponsiveHeaderRenderer inside twoColumn tabs', () => {
    const responsiveMeta = parseYouTubePlaylistMeta(responsiveHeaderRoot)
    expect(responsiveMeta.playlistName).toBe('Responsive PL')
    expect(responsiveMeta.coverUrl).toBe('https://img/responsive-cover.jpg')
    expect(parseYouTubePlaylistTracks(responsiveHeaderRoot).length).toBe(1)
  })
})

describe('album detail parsing', () => {
  it('fills missing or video-only covers, artist and album from the album header', () => {
    const tracks = parseYouTubePlaylistTracks(albumDetailRoot({
      playlistId: 'OLAK5uy_album',
      rows: [
        albumTrackRow('atv001', 'Threshold'),
        albumTrackRow('omv001', 'Utopia', { thumbnailUrl: 'https://i.ytimg.com/vi/omv001/sddefault.jpg' }),
        albumTrackRow('feat01', 'Duet', { artist: 'The Rose, Guest' }),
      ],
    }))

    expect(tracks.map(track => track.coverUrl)).toEqual([ALBUM_COVER, ALBUM_COVER, ALBUM_COVER])
    expect(tracks.map(track => track.artist)).toEqual(['The Rose', 'The Rose', 'The Rose, Guest'])
    expect(tracks.map(track => track.album)).toEqual(['ROSE', 'ROSE', 'ROSE'])
    // 收藏、同步和下载读的是 syncPayload，必须与展示字段一致
    expect(tracks[1].syncPayload).toMatchObject({ coverUrl: ALBUM_COVER, artist: 'The Rose', album: 'ROSE' })
  })

  it('recognises an album page by its canonical OLAK5uy_ link alone', () => {
    const root = albumDetailRoot({
      playlistId: '',
      urlCanonical: 'https://music.youtube.com/playlist?list=OLAK5uy_album',
      rows: [albumTrackRow('atv001', 'Threshold')],
    })
    expect(parseYouTubePlaylistTracks(root)[0]).toMatchObject({ coverUrl: ALBUM_COVER, album: 'ROSE' })
  })

  it('treats an MPRE route as an album even without any OLAK5uy_ marker', () => {
    // Android YouTubeMusicPlaylistDetailPaginationTest 的 MPREb 夹具：页头没有按钮，第三列是本地化播放量
    const root = albumDetailRoot({ playlistId: '', rows: [albumTrackRow('track', 'Dancing Queen', { thirdColumn: '1,7 Mrd. Wiedergaben' })] })
    expect(parseYouTubePlaylistTracks(root)[0].album).toBe('1,7 Mrd. Wiedergaben')

    for (const browseId of ['MPREbExample', 'OLAK5uy_album', 'VLOLAK5uy_album']) {
      expect(parseYouTubePlaylistTracks(root, { browseId })[0], browseId).toMatchObject({
        artist: 'The Rose', album: 'ROSE', coverUrl: ALBUM_COVER,
      })
    }
  })

  it('fills a regular playlist row from the playlist when the row lacks cover, artist or album', () => {
    const tracks = parseYouTubePlaylistTracks(albumDetailRoot({
      playlistId: 'PLregular',
      rows: [albumTrackRow('upload1', 'Home video', { thirdColumn: '' })],
    }), { browseId: 'VLPLregular' })
    expect(tracks[0]).toMatchObject({
      coverUrl: 'https://i.ytimg.com/vi/upload1/hqdefault.jpg',
      artist: 'The Rose',
      album: 'ROSE',
    })
    expect(tracks[0].syncPayload).toMatchObject({
      coverUrl: 'https://i.ytimg.com/vi/upload1/hqdefault.jpg', artist: 'The Rose', album: 'ROSE',
    })
  })

  it('keeps per-row covers and the album column on regular playlists', () => {
    const tracks = parseYouTubePlaylistTracks(albumDetailRoot({
      playlistId: 'PLregular',
      rows: [albumTrackRow('vid001', 'Song A', {
        artist: 'Artist A',
        thumbnailUrl: 'https://img/track.jpg',
        thirdColumn: 'Album A',
      })],
    }))
    expect(tracks[0]).toMatchObject({ coverUrl: 'https://img/track.jpg', artist: 'Artist A', album: 'Album A' })
  })
})

describe('parseYouTubePlaylistTrackCount', () => {
  const rows = [albumTrackRow('v1', 'One'), albumTrackRow('v2', 'Two')]

  it('prefers the count declared in the header', () => {
    const root = albumDetailRoot({ playlistId: 'PLregular', rows })
    const header = root.contents.twoColumnBrowseResultsRenderer.tabs[0].tabRenderer.content.sectionListRenderer
      .contents[0].musicResponsiveHeaderRenderer as Record<string, unknown>
    header.secondSubtitle = { runs: [{ text: '1,033 songs' }, { text: ' • ' }, { text: '70+ hours' }] }
    expect(parseYouTubePlaylistTrackCount(root)).toBe(1033)
  })

  it('counts loaded rows only when the whole playlist is on the page', () => {
    const complete = albumDetailRoot({ playlistId: 'PLregular', rows })
    expect(parseYouTubePlaylistTrackCount(complete)).toBe(2)
    expect(parseYouTubePlaylistTrackCount({ ...complete, _neriContinuationIncomplete: true })).toBe(0)
    expect(parseYouTubePlaylistTrackCount({})).toBe(0)
  })
})

describe('isYouTubePlaylistConfirmedEmpty', () => {
  it('only trusts a complete page whose header declares no tracks', () => {
    const emptied = albumDetailRoot({ playlistId: 'PLemptied', rows: [] })
    expect(isYouTubePlaylistConfirmedEmpty(emptied)).toBe(true)
    // 续页中断、缺页头或页头声明了曲目却一首没解析出来，都更像响应残缺
    expect(isYouTubePlaylistConfirmedEmpty({ ...emptied, _neriContinuationIncomplete: true })).toBe(false)
    expect(isYouTubePlaylistConfirmedEmpty({})).toBe(false)
    const declared = albumDetailRoot({ playlistId: 'PLbroken', rows: [] })
    const header = declared.contents.twoColumnBrowseResultsRenderer.tabs[0].tabRenderer.content.sectionListRenderer
      .contents[0].musicResponsiveHeaderRenderer as Record<string, unknown>
    header.secondSubtitle = { runs: [{ text: '12 songs' }] }
    expect(isYouTubePlaylistConfirmedEmpty(declared)).toBe(false)
    expect(isYouTubePlaylistConfirmedEmpty(albumDetailRoot({ playlistId: 'PLfull', rows: [albumTrackRow('v1', 'One')] }))).toBe(false)
  })
})

describe('shared parser wiring', () => {
  it('is used by YouTubePlaylistView and the recommend store', () => {
    const viewSource = readFileSync(
      new URL('../../../views/YouTubePlaylistView.vue', import.meta.url),
      'utf8',
    )
    expect(viewSource).toMatch(/parseYouTubePlaylistDetailTracks/)
    expect(viewSource).toMatch(/parseYouTubePlaylistMeta/)
    // 确认清空时删掉旧缓存，重开不能恢复已删除的曲目
    expect(viewSource).toMatch(/confirmedEmpty: isYouTubePlaylistConfirmedEmpty\(data\)/)
    expect(viewSource).toMatch(/if \(!detail\.confirmedEmpty\) return\n[^\n]*\n\s*if \(cacheKey\) void replacePlaylistDetailCache\(cacheKey, \{ tracks: \[\] \}\)/)
    // 确认清空后收藏快照也要同步，不能留着旧曲目
    expect(viewSource).toMatch(/\}\n\s*\/\/ 离场动画期间[^\n]*\n\s*if \(route\.params\.browseId === browseId\) syncFavorite\(\)/)

    const recommendSource = readFileSync(
      new URL('../../../stores/recommend.ts', import.meta.url),
      'utf8',
    )
    expect(recommendSource).toMatch(/parseYouTubeLibraryPlaylistsShared/)
  })
})

describe('isYouTubePlaylistIncomplete', () => {
  it('只认后端写入的分页中断标记', () => {
    expect(isYouTubePlaylistIncomplete({ _neriContinuationIncomplete: true })).toBe(true)
    expect(isYouTubePlaylistIncomplete({ _neriContinuationIncomplete: 'true' })).toBe(false)
    expect(isYouTubePlaylistIncomplete({ contents: {} })).toBe(false)
    expect(isYouTubePlaylistIncomplete(null)).toBe(false)
  })
})

describe('playlist detail deep-search fallback', () => {
  const row = albumTrackRow('deep01', 'Deep Song', { artist: 'Deep Artist', thirdColumn: 'Deep Album' })

  it('finds rows nested anywhere when no known shelf holds them, counting a shared row once', () => {
    const root = { unknownLayout: { first: [row], second: { again: row, other: [albumTrackRow('deep02', 'Second')] } } }
    expect(parseYouTubePlaylistTracks(root).map(track => track.id)).toEqual(['youtube:deep02', 'youtube:deep01'])
  })

  it('returns nothing for responses that are not objects', () => {
    expect(parseYouTubePlaylistTracks(null)).toEqual([])
    expect(parseYouTubePlaylistTracks('not json')).toEqual([])
  })

  it('stops searching once a response grows past the node limit', () => {
    const padded = (count: number) => ({ rows: [row], padding: Array.from({ length: count }, () => ({})) })
    expect(parseYouTubePlaylistTracks(padded(10)).map(track => track.id)).toEqual(['youtube:deep01'])
    // 深搜后进先出，填充节点先被展开，节点数超过上限后剩下的行不再查找
    expect(parseYouTubePlaylistTracks(padded(9000))).toEqual([])
  })
})

describe('parseYouTubeHomeFeed', () => {
  const browse = (browseId: string, pageType?: string) => ({
    browseEndpoint: {
      browseId,
      ...(pageType ? { browseEndpointContextSupportedConfigs: { browseEndpointContextMusicConfig: { pageType } } } : {}),
    },
  })
  const run = (text: string, navigationEndpoint?: unknown) => (navigationEndpoint ? { text, navigationEndpoint } : { text })
  const twoRow = (title: string, subtitleRuns: unknown[], extra: Record<string, unknown> = {}) => ({
    musicTwoRowItemRenderer: { title: { runs: [run(title)] }, subtitle: { runs: subtitleRuns }, ...extra },
  })
  const flexColumn = (...runs: unknown[]) => ({ musicResponsiveListItemFlexColumnRenderer: { text: { runs } } })
  const carousel = (title: string, contents: unknown[]) => ({ musicCarouselShelfRenderer: {
    header: { musicCarouselShelfBasicHeaderRenderer: { title: { runs: [run(title)] } } }, contents,
  } })
  const homePage = (...sections: unknown[]) => ({ contents: { sectionListRenderer: { contents: sections } } })
  const onlyShelf = (...items: unknown[]) => parseYouTubeHomeFeed(homePage(carousel('Shelf', items)))[0].items

  it('reads linked artists and albums from the subtitle and ignores plain or unrelated runs', () => {
    const [item] = onlyShelf(twoRow('Song A', [
      run('Song'), run(' • '),
      run('Singer A', browse('UCsinger')),
      run(' & '),
      run('Singer B', browse('FEmusic_artist', 'MUSIC_PAGE_TYPE_ARTIST')),
      run('Singer A', browse('UCsinger')),
      run('   ', browse('UCblank')),
      { navigationEndpoint: browse('UCnotext') },
      run('Mix', browse('VLmix', 'MUSIC_PAGE_TYPE_PLAYLIST')),
      run(' • '),
      run('3:45'),
    ], {
      navigationEndpoint: { watchEndpoint: { videoId: ' vid-a ' } },
      thumbnailRenderer: { musicThumbnailRenderer: { thumbnail: { thumbnails: [{ url: 'https://img/a.jpg' }] } } },
    }))
    expect(item).toEqual({
      title: 'Song A',
      subtitle: 'Song • Singer A & Singer BSinger A   Mix • 3:45',
      coverUrl: 'https://img/a.jpg',
      browseId: undefined,
      videoId: 'vid-a',
      pageType: undefined,
      durationMs: 225_000,
      artist: 'Singer A / Singer B',
      album: undefined,
    })
  })

  it('recognises album links by MPRE id, release detail id or album page type', () => {
    const albums = onlyShelf(
      twoRow('One', [run('By prefix', browse('MPREb_one'))]),
      twoRow('Two', [run('By release', browse('FEmusic_release_detail_two'))]),
      twoRow('Three', [run('By type', browse('OLAK5uy_three', 'MUSIC_PAGE_TYPE_ALBUM'))]),
      twoRow('Four', [run('First', browse('MPREb_a')), run('Last', browse('MPREb_b'))]),
    ).map(item => item.album)
    expect(albums).toEqual(['By prefix', 'By release', 'By type', 'Last'])
  })

  it('reads list rows from their flex columns and falls back to the title link for the route', () => {
    const [item] = onlyShelf({
      musicResponsiveListItemRenderer: {
        flexColumns: [
          flexColumn(run('Row Title', browse('MPREb_row', 'MUSIC_PAGE_TYPE_ALBUM'))),
          flexColumn(run('Album'), run(' • '), run('Row Singer', browse('UCrow'))),
          flexColumn(run('Row Album', browse('MPREb_row'))),
        ],
        fixedColumns: [{ musicResponsiveListItemFixedColumnRenderer: { text: { runs: [run('4:05')] } } }],
        thumbnail: { musicThumbnailRenderer: { thumbnail: { thumbnails: [{ url: 'https://img/row.jpg' }] } } },
      },
    })
    expect(item).toEqual({
      title: 'Row Title',
      subtitle: 'Album • Row Singer',
      coverUrl: 'https://img/row.jpg',
      browseId: 'MPREb_row',
      videoId: undefined,
      pageType: 'MUSIC_PAGE_TYPE_ALBUM',
      durationMs: 245_000,
      artist: 'Row Singer',
      album: 'Row Album',
    })
  })

  it('drops entries without a known renderer or a title', () => {
    const items = onlyShelf(
      { musicMultiRowListItemRenderer: { title: { runs: [run('Podcast')] } } },
      twoRow('   ', []),
      twoRow('Kept', [], { navigationEndpoint: browse('VLkept') }),
    )
    expect(items.map(item => [item.title, item.browseId])).toEqual([['Kept', 'VLkept']])
  })

  it('keeps titled carousels, list and grid shelves, including empty shelves that can still continue', () => {
    const kept = twoRow('Item', [], { navigationEndpoint: browse('VLitem') })
    const shelves = parseYouTubeHomeFeed(homePage(
      carousel('Carousel', [kept]),
      { musicCarouselShelfRenderer: { contents: [kept] } },
      { musicShelfRenderer: { title: { runs: [run('List')] }, contents: [kept] } },
      { gridRenderer: {
        header: { gridHeaderRenderer: { title: { runs: [run('Grid')] } } },
        items: [],
        continuations: [{ nextContinuationData: { continuation: 'grid-more' } }],
      } },
      { musicShelfRenderer: { title: { runs: [run('Empty')] }, contents: [] } },
    ))
    expect(shelves.map(shelf => [shelf.title, shelf.items.length, shelf.continuation])).toEqual([
      ['Carousel', 1, undefined],
      ['List', 1, undefined],
      ['Grid', 0, 'grid-more'],
    ])
  })
})
