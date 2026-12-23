import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'
import { inlineServerImports } from './server-module-loader.mjs'

async function loadModule(path, dependencies = {}) {
  let source = inlineServerImports(await readFile(new URL(path, import.meta.url), 'utf8'))
  for (const [name, url] of Object.entries(dependencies)) {
    source = source.replace(`from '${name}'`, `from ${JSON.stringify(url)}`)
  }
  const compiled = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
  }).outputText
  const url = `data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`
  return { module: await import(url), url }
}

const layoutPath = '../src/modules/youtube/youtubeHomeLayout.ts'
assert.ok(existsSync(new URL(layoutPath, import.meta.url)), 'YouTube 首页分类尚未实现')
const { module: { buildYoutubeHomeSections, homeFeedItemToTrack, looksLikeYoutubeStatText, youtubeHomeItemKind, YOUTUBE_STAT_TOKENS } } = await loadModule(layoutPath)
const { module: { resolvePlaybackQueueStartIndex } } = await loadModule('../src/modules/playback/playbackQueue.ts')
const { url: coverUrl } = await loadModule('../src/utils/trackCover.ts')
const { url: jsonUrl } = await loadModule('../src/utils/json.ts')
const { url: contentUrl } = await loadModule('../src/modules/youtube/youtubeContent.ts', { '@/utils/json': jsonUrl })
const { module: { parseYouTubeHomeFeed, extractYouTubeHomeContinuation, parseYouTubeHomeShelfContinuation } } = await loadModule('../src/modules/youtube/youtubePlaylistParse.ts', {
  '@/utils/trackCover': coverUrl,
  '@/utils/json': jsonUrl,
  './youtubeContent': contentUrl,
})

const song = (videoId, overrides = {}) => ({ title: `歌曲 ${videoId}`, subtitle: '歌曲 • 歌手 • 专辑 • 3:15 • 42 views', coverUrl: 'https://cover.test/song.jpg', videoId, durationMs: 195000, ...overrides })
const playlist = (browseId, overrides = {}) => ({ title: `歌单 ${browseId}`, subtitle: '12 songs', coverUrl: 'https://cover.test/playlist.jpg', browseId, ...overrides })
const shelf = (title, items) => ({ title, items })

const feed = [
  shelf('猜你喜欢但不是歌曲', [playlist('VL-first')]),
  shelf('每日 / 发现', [song('daily')]),
  shelf('Recommended_for-you', [song('guess')]),
  shelf('Oldies', [song('old'), playlist('VL-mixed')]),
  shelf('API 原序歌单', [playlist('VL-next')]),
  shelf('Guess you like later', [song('later')]),
  shelf('普通全歌曲', [song('plain')]),
  shelf('专辑', [playlist('VL-album', { pageType: 'MUSIC_PAGE_TYPE_ALBUM' })]),
]
const original = structuredClone(feed)
const sections = buildYoutubeHomeSections(feed)
assert.deepEqual(sections.map(section => section.titleKey || section.title), [
  'home.youtube_guess', 'home.youtube_daily', 'home.youtube_more',
  '猜你喜欢但不是歌曲', 'Oldies', 'API 原序歌单', 'Guess you like later', '普通全歌曲', '专辑',
])
// 专辑卡片留在自己的货架里（对齐 Android ALBUM 分类），不混进「更多推荐」歌单
assert.deepEqual(sections.at(-1).playlists, [{
  id: 'VL-album', name: '歌单 VL-album', coverUrl: 'https://cover.test/playlist.jpg', trackCount: 0, playCount: 0,
  cardType: 'album', subtitle: '12 songs',
}])
assert.deepEqual(sections.slice(0, 3).map(section => section.icon), ['radar', 'explore', 'star'])
assert.equal(new Set(sections.map(section => section.key)).size, sections.length)
assert.deepEqual(sections[0].songs.map(track => track.id), ['youtube:guess'])
assert.deepEqual(sections[1].songs.map(track => track.id), ['youtube:daily'])
assert.deepEqual(sections[2].playlists.map(item => item.id), ['VL-first', 'VL-mixed', 'VL-next'])
assert.equal(sections.find(section => section.title === 'Oldies').kind, 'songs')
assert.deepEqual(sections.find(section => section.title === 'Oldies').songs.map(track => track.id), ['youtube:old'])
assert.deepEqual(sections[0].songs[0], {
  id: 'youtube:guess', title: '歌曲 guess', artist: '歌手', album: '专辑', durationMs: 195000,
  coverUrl: 'https://cover.test/song.jpg', audioUrl: '', source: 'youtube',
  playlistKey: 'youtube-home:youtube_guess:0:youtube:guess',
  syncPayload: {
    id: 'guess', name: '歌曲 guess', artist: '歌手', album: '专辑', durationMs: 195000,
    coverUrl: 'https://cover.test/song.jpg', mediaUri: 'ytmusic://video/guess',
    channelId: 'youtube_music', audioId: 'guess',
  },
})
assert.deepEqual(feed, original, '转换不能修改推荐缓存')

for (const title of ['再听一遍', '老歌重温', '翻唱与混音', '每日发现', '猜你喜欢', 'listen-again', 'oldies', 'Covers / and Remixes', 'daily_discover']) {
  const result = buildYoutubeHomeSections([shelf(title, [song('one'), playlist('VL-two')])])
  assert.equal(result.find(section => section.songs.length)?.songs[0].id, 'youtube:one', title)
}
for (const title of ['guess.you.like', 'discover.daily']) {
  const result = buildYoutubeHomeSections([shelf(title, [song('one')])])
  assert.ok(result.every(section => !['home.youtube_guess', 'home.youtube_daily'].includes(section.titleKey)), '只规范化 Android 指定的分隔符')
}
const ordinaryMixed = buildYoutubeHomeSections([shelf('普通混合', [song('hidden'), playlist('VL-visible')])])
assert.ok(ordinaryMixed.every(section => section.songs.length === 0))
assert.deepEqual(ordinaryMixed.at(-1).playlists.map(item => item.id), ['VL-visible'])

const many = Array.from({ length: 30 }, (_, index) => playlist(`VL-${index}`))
const limited = buildYoutubeHomeSections([
  shelf('第一页', [playlist('VL-0'), playlist('VL-0'), playlist('VL-explicit-album', { pageType: 'music_page_type_album' }), playlist('PL-no-type')]),
  shelf('第二页', many),
])
assert.deepEqual(limited.find(section => section.titleKey === 'home.youtube_more').playlists.map(item => item.id), many.slice(0, 24).map(item => item.browseId))
assert.deepEqual(limited.find(section => section.titleKey === 'home.youtube_more').playlists[0], {
  id: 'VL-0', name: '歌单 VL-0', coverUrl: 'https://cover.test/playlist.jpg', trackCount: 0, playCount: 0,
})
assert.equal(limited.find(section => section.title === '第二页').playlists.length, 30, '24 只限制全局推荐歌单区')
const typed = buildYoutubeHomeSections([shelf('类型', [
  playlist('non-VL', { pageType: 'MUSIC_PAGE_TYPE_PLAYLIST' }),
  playlist('VL-artist', { pageType: 'MUSIC_PAGE_TYPE_ARTIST' }),
  playlist('VL-audio', { pageType: 'MUSIC_PAGE_TYPE_AUDIOBOOK' }),
  playlist('VL-fallback'),
  playlist('   ', { pageType: 'MUSIC_PAGE_TYPE_PLAYLIST' }),
])])
assert.deepEqual(typed[0].playlists.map(item => item.id), ['non-VL', 'VL-fallback'])
assert.deepEqual(buildYoutubeHomeSections([]), [])
assert.deepEqual(buildYoutubeHomeSections([shelf('空', [])]), [])

const allSongs = buildYoutubeHomeSections([shelf('完整列表', Array.from({ length: 35 }, (_, index) => song(String(index))))])
assert.equal(allSongs[0].songs.length, 35, 'Android YouTube 歌曲区映射整列表')
const duplicateFeed = [shelf('猜你喜欢', [song('repeated'), song('between'), song('repeated')])]
const occurrences = buildYoutubeHomeSections(duplicateFeed)[0].songs
assert.equal(new Set(occurrences.map(track => track.playlistKey)).size, 3, '同一 video 的各出现位置必须不同')
assert.deepEqual(occurrences.map(track => track.playlistKey), buildYoutubeHomeSections(duplicateFeed)[0].songs.map(track => track.playlistKey), '相同 feed 的位置标识应稳定')
assert.equal(resolvePlaybackQueueStartIndex(occurrences, occurrences[2].id, occurrences[2].playlistKey), 2, '选择第二次出现必须从该位置开始播放')
const fallback = buildYoutubeHomeSections([shelf('回退专辑', [song('fallback', { subtitle: '视频 | 3:01 | 1.2万 订阅者', durationMs: undefined })])])[0].songs[0]
assert.equal(fallback.artist, 'YouTube Music')
assert.equal(fallback.album, '回退专辑')
assert.equal(fallback.durationMs, 0)

// 统计词表两端各一份：搜索行在 Rust 解析，首页和探索卡片在前端解析，必须同步维护
const searchSource = await readFile(new URL('../src-tauri/crates/neri-platform/src/api/youtube/search.rs', import.meta.url), 'utf8')
const rustTokens = [.../const SEARCH_STAT_TOKENS: &\[&str\] = &\[([\s\S]*?)\];/.exec(searchSource)[1].matchAll(/"([^"]+)"/g)].map(match => match[1])
assert.deepEqual([...YOUTUBE_STAT_TOKENS], rustTokens)
for (const text of ['1.2億回視聴', '1,7 Mrd. Wiedergaben', '조회수 1.2억회', '12 M de vues', '42 views', '３回再生']) {
  assert.ok(looksLikeYoutubeStatText(text), text)
}
for (const text of ['Preview', 'Monthly Club', '订阅者', 'Viewer 2']) {
  assert.equal(looksLikeYoutubeStatText(text), text === 'Viewer 2', text)
}
for (const [subtitle, artist, album] of [
  ['Artist • 1.2億回視聴 • 3:45', 'Artist', '日本货架'],
  ['Song • Künstler • 1,7 Mrd. Wiedergaben', 'Künstler', '日本货架'],
  ['가수 • 조회수 1.2억회 • 3:45', '가수', '日本货架'],
  ['Preview • Monthly Club • 3:45', 'Preview', 'Monthly Club'],
]) {
  const track = homeFeedItemToTrack(song('meta', { subtitle }), '日本货架')
  assert.equal(track.artist, artist, subtitle)
  assert.equal(track.album, album, subtitle)
}

// 探索页卡片与首页共用转换：不能把整段副标题写进歌手，收藏和同步读的 syncPayload 也要一致
const exploreTrack = homeFeedItemToTrack(song('explore', { subtitle: '歌曲 • 某歌手 • 1.2亿次播放', durationMs: 200000 }), '探索货架')
assert.deepEqual(
  { artist: exploreTrack.artist, album: exploreTrack.album, source: exploreTrack.source },
  { artist: '某歌手', album: '探索货架', source: 'youtube' },
)
assert.deepEqual(exploreTrack.syncPayload, {
  id: 'explore', name: '歌曲 explore', artist: '某歌手', album: '探索货架', durationMs: 200000,
  coverUrl: 'https://cover.test/song.jpg', mediaUri: 'ytmusic://video/explore',
  channelId: 'youtube_music', audioId: 'explore',
})
assert.equal(homeFeedItemToTrack(playlist('VL-not-song'), '探索货架'), null)
const exploreSource = await readFile(new URL('../src/views/ExploreView.vue', import.meta.url), 'utf8')
assert.match(exploreSource, /homeFeedItemToTrack\(item, shelfTitle\)/)
assert.doesNotMatch(exploreSource, /artist: item\.subtitle/)
// 内容偏好变了要作废关键词兜底货架，旧偏好下在途的请求也不能再填回来
assert.match(exploreSource, /watch\(\(\) => recommend\.youtubeCatalogRevision, \(\) => \{[\s\S]*?resetYoutubeDiscoveryShelves\(\)\n\s*if \(activeTab\.value !== 'youtube'\) return/)
assert.match(exploreSource, /function resetYoutubeDiscoveryShelves\(\) \{\n\s*discoveryRequestIds\.youtube\+\+\n\s*youtubeDiscoveryShelves\.value = \[\]/)
assert.match(exploreSource, /if \(requestId === discoveryRequestIds\[platform\]\) target\.value = /)
// 清空搜索词回到发现状态时补载已作废的货架
assert.match(exploreSource, /searchStore\.clear\(\)\n[^\n]*\n\s*if \(activeTab\.value === 'youtube'\) void loadYoutubeDiscovery\(\)/)

const browseEndpoint = (browseId, pageType) => ({ browseId, browseEndpointContextSupportedConfigs: { browseEndpointContextMusicConfig: { pageType } } })
const parsed = parseYouTubeHomeFeed({ contents: { sectionListRenderer: { contents: [{ musicCarouselShelfRenderer: {
  header: { musicCarouselShelfBasicHeaderRenderer: { title: { simpleText: '解析字段' } } },
  contents: [
    { musicTwoRowItemRenderer: {
      title: { simpleText: '专辑' }, navigationEndpoint: { browseEndpoint: browseEndpoint('VL-not-playlist', 'MUSIC_PAGE_TYPE_ALBUM') },
    } },
    { musicTwoRowItemRenderer: {
      title: { simpleText: '双行歌曲' }, navigationEndpoint: { watchEndpoint: { videoId: 'two-row' } },
      subtitle: { runs: [{ text: 'Artist' }, { text: ' • ' }, { text: 'Album' }, { text: ' • ' }, { text: '4:05' }] },
    } },
    { musicResponsiveListItemRenderer: {
      playlistItemData: { videoId: 'responsive' },
      navigationEndpoint: { browseEndpoint: browseEndpoint('VL-responsive', 'MUSIC_PAGE_TYPE_PLAYLIST') },
      flexColumns: [{ musicResponsiveListItemFlexColumnRenderer: { text: { simpleText: '列表歌曲' } } }],
      fixedColumns: [{ musicResponsiveListItemFixedColumnRenderer: { text: { simpleText: '2:30' } } }],
    } },
  ],
} }] } } })
assert.equal(parsed[0].items[0].pageType, 'MUSIC_PAGE_TYPE_ALBUM')
assert.equal(parsed[0].items[1].durationMs, 245000)
assert.equal(parsed[0].items[2].durationMs, 150000)
assert.equal(parsed[0].items[2].pageType, 'MUSIC_PAGE_TYPE_PLAYLIST')
const parsedSections = buildYoutubeHomeSections(parsed)
assert.ok(parsedSections.find(section => section.titleKey === 'home.youtube_more').playlists.every(item => item.id !== 'VL-not-playlist'), '专辑不进更多推荐歌单')
assert.equal(parsedSections.find(section => section.title === '解析字段').playlists.find(item => item.id === 'VL-not-playlist').cardType, 'album')

// 卡片分类对齐 Android internationalHomeKind：页面类型优先，没有页面类型再看 browseId 前缀，最后才看 videoId
for (const [item, kind] of [
  [{ browseId: 'MPREb', pageType: 'MUSIC_PAGE_TYPE_ALBUM', videoId: 'v' }, 'album'],
  [{ browseId: 'VLPL', pageType: 'MUSIC_PAGE_TYPE_PLAYLIST', videoId: 'v' }, 'playlist'],
  [{ browseId: 'UCx', pageType: 'MUSIC_PAGE_TYPE_ARTIST' }, 'artist'],
  [{ browseId: 'UCx', pageType: 'MUSIC_PAGE_TYPE_USER_CHANNEL' }, 'artist'],
  [{ browseId: 'MPREb' }, 'album'],
  [{ browseId: 'UCx' }, 'artist'],
  [{ browseId: 'VLPL', videoId: 'v' }, 'track'],
  [{ browseId: 'VLPL' }, 'playlist'],
  [{ browseId: 'PLx' }, null],
  [{ browseId: 'VLPL', pageType: 'MUSIC_PAGE_TYPE_AUDIOBOOK' }, null],
  [{ pageType: 'MUSIC_PAGE_TYPE_ALBUM' }, null],
  [{ videoId: ' ' }, null],
]) {
  assert.equal(youtubeHomeItemKind({ title: 't', subtitle: '', coverUrl: '', ...item }), kind, JSON.stringify(item))
}
const collections = buildYoutubeHomeSections([shelf('新发行与艺人', [
  playlist('MPREb_new', { pageType: 'MUSIC_PAGE_TYPE_ALBUM', subtitle: 'Album • Singer' }),
  playlist('UCsinger', { pageType: 'MUSIC_PAGE_TYPE_ARTIST', subtitle: '1M subscribers' }),
  playlist('VLPLmix'),
])])
assert.deepEqual(collections.map(section => section.titleKey || section.title), ['home.youtube_more', '新发行与艺人'])
assert.deepEqual(collections[0].playlists.map(item => item.id), ['VLPLmix'])
assert.deepEqual(collections[1].playlists.map(item => [item.id, item.cardType ?? 'playlist', item.subtitle ?? '']), [
  ['MPREb_new', 'album', 'Album • Singer'], ['UCsinger', 'artist', '1M subscribers'], ['VLPLmix', 'playlist', ''],
])

// 链接里的歌手和专辑优先于副标题拆分；只有歌手链接时专辑用货架标题（对齐 Android toPlayableSongItem）
const linkedTrack = homeFeedItemToTrack(song('linked', { subtitle: 'Song • A & B • Old album • 3:15', artist: 'A / B', album: 'Linked album' }), '货架')
assert.deepEqual([linkedTrack.artist, linkedTrack.album, linkedTrack.syncPayload.artist], ['A / B', 'Linked album', 'A / B'])
const artistOnly = homeFeedItemToTrack(song('artist-only', { subtitle: 'Song • A • Plain album', artist: 'A' }), '货架')
assert.deepEqual([artistOnly.artist, artistOnly.album], ['A', '货架'])
const albumOnly = homeFeedItemToTrack(song('album-only', { subtitle: 'Song • Plain artist • Plain album', album: 'Linked album' }), '货架')
assert.deepEqual([albumOnly.artist, albumOnly.album], ['Plain artist', 'Linked album'])

// 歌曲行的歌手和专辑读带链接的 runs，并保留 watch 路由和时长（移植 Android homeSongRowsUseLinkedCreditsAndKeepPlayableRoutesAndDurations）
const linked = (text, browseId, pageType = '') => ({ text, navigationEndpoint: { browseEndpoint: browseEndpoint(browseId, pageType) } })
const credits = (...runs) => ({ musicResponsiveListItemFlexColumnRenderer: { text: { runs } } })
const flexText = text => ({ musicResponsiveListItemFlexColumnRenderer: { text: { simpleText: text } } })
const songRow = (title, album, watch) => ({ musicResponsiveListItemRenderer: {
  ...(watch ? { navigationEndpoint: { watchEndpoint: { videoId: 'watch-track' } } } : {}),
  playlistItemData: { videoId: 'playlist-track' },
  flexColumns: [
    flexText(title),
    credits(linked(' A ', 'UC-a'), { text: ' / ' }, linked('A', 'UC-a'), linked('B', 'artist-b', 'MUSIC_PAGE_TYPE_ARTIST'),
      linked(' ', 'UC-blank'), linked('Other playlist', 'VLmix', 'MUSIC_PAGE_TYPE_PLAYLIST')),
    credits(album), flexText('3:01'),
  ],
  ...(watch ? { fixedColumns: [{ musicResponsiveListItemFixedColumnRenderer: { text: { simpleText: '4:02' } } }] } : {}),
} })
const browseRoot = (...sections) => ({ contents: { singleColumnBrowseResultsRenderer: { tabs: [{ tabRenderer: { content: { sectionListRenderer: { contents: sections } } } }] } } })
const songItems = parseYouTubeHomeFeed(browseRoot({ musicShelfRenderer: {
  title: { simpleText: 'Songs' },
  contents: [
    songRow(' ', linked('Ignored', 'MPRE-blank'), false),
    songRow('One', linked('First album', 'MPRE-album'), true),
    songRow('Two', linked('Second album', 'album-b', 'MUSIC_PAGE_TYPE_ALBUM'), false),
    songRow('Three', linked('Third album', 'release_detail?id=c'), false),
  ],
} }))[0].items
assert.deepEqual(songItems.map(item => item.title), ['One', 'Two', 'Three'])
assert.deepEqual(songItems.map(item => item.album), ['First album', 'Second album', 'Third album'])
assert.ok(songItems.every(item => item.artist === 'A / B'))
assert.deepEqual(songItems.map(item => item.videoId), ['watch-track', 'playlist-track', 'playlist-track'])
assert.deepEqual(songItems.map(item => item.durationMs), [242000, 181000, 181000])

// 双行卡片读副标题链接；列表卡片没有导航时退回标题链接（移植 Android homeReadsTypedSubtitleLinksAndResponsiveCollectionRoutes）
const typedLinks = parseYouTubeHomeShelfContinuation({ continuationContents: { musicShelfContinuation: { contents: [
  { musicTwoRowItemRenderer: {
    title: { simpleText: '曲' }, navigationEndpoint: { watchEndpoint: { videoId: 'track' } },
    subtitle: { runs: [{ text: '楽曲' }, { text: ' • ' }, linked('歌手', 'UCartist'), { text: ' • ' }, linked('盤', 'MPREalbum')] },
  } },
  { musicResponsiveListItemRenderer: { flexColumns: [credits(linked('作品集', 'MPREcollection'))] } },
] } } })
assert.deepEqual([typedLinks.items[0].artist, typedLinks.items[0].album, typedLinks.items[1].browseId], ['歌手', '盤', 'MPREcollection'])
assert.equal(youtubeHomeItemKind(typedLinks.items[1]), 'album')
assert.equal(typedLinks.continuation, undefined)

// 无标题头的轮播跳过；标题缺失但有条目的货架保留；网格与列表货架都算（移植 Android 首页货架边界用例）
const carousel = (header, contents) => ({ musicCarouselShelfRenderer: { ...(header ? { header: { musicCarouselShelfBasicHeaderRenderer: header } } : {}), contents } })
const browsable = { musicTwoRowItemRenderer: {
  title: { simpleText: 'Browsable' },
  navigationEndpoint: { browseEndpoint: browseEndpoint('VLbrowse', 'MUSIC_PAGE_TYPE_PLAYLIST') },
  thumbnailRenderer: { musicThumbnailRenderer: { thumbnail: { thumbnails: [{ url: 'https://example.com/cover' }] } } },
} }
const boundary = parseYouTubeHomeFeed({ continuationContents: { sectionListContinuation: { contents: [
  carousel(null, [browsable]),
  carousel({}, []),
  carousel({ title: { simpleText: 'For you' } }, [browsable, { musicTwoRowItemRenderer: { title: { simpleText: 'Without route' } } }]),
  carousel({}, [{ musicTwoRowItemRenderer: { title: { simpleText: 'Song' }, navigationEndpoint: { watchEndpoint: { videoId: 'video-1' } } } }]),
] } } })
assert.deepEqual(boundary.map(item => item.title), ['For you', ''])
assert.deepEqual(boundary[0].items.map(item => [item.title, item.browseId ?? '', item.pageType ?? '']), [
  ['Browsable', 'VLbrowse', 'MUSIC_PAGE_TYPE_PLAYLIST'], ['Without route', '', ''],
])
assert.equal(boundary[1].items[0].videoId, 'video-1')

// 只剩续页 token 的空货架也要保留，整页续页 token 来自页尾的 continuationItemRenderer（移植 Android 首页分页用例）
const continuationItem = token => ({ continuationItemRenderer: { continuationEndpoint: { continuationCommand: { token } } } })
const grid = { gridRenderer: { header: { gridHeaderRenderer: { title: { simpleText: 'Discover' } } }, items: [
  { musicTwoRowItemRenderer: { title: { simpleText: 'visible' }, navigationEndpoint: { watchEndpoint: { videoId: 'visible' } } } },
] } }
const paged = { contents: { sectionListRenderer: { contents: [
  grid,
  { musicShelfRenderer: { title: { simpleText: 'Mixes' }, contents: [continuationItem('shelf-next')] } },
  { musicCarouselShelfRenderer: { header: { musicCarouselShelfBasicHeaderRenderer: { title: { simpleText: 'Empty' } } }, contents: [] } },
  continuationItem('page-next'),
] } } }
assert.deepEqual(parseYouTubeHomeFeed(paged).map(item => [item.title, item.items.length, item.continuation ?? '']), [
  ['Discover', 1, ''], ['Mixes', 0, 'shelf-next'],
])
assert.equal(extractYouTubeHomeContinuation(paged), 'page-next')
const sectionToken = { contents: { sectionListRenderer: { contents: [grid], continuations: [{ nextContinuationData: { continuation: 'listed' } }] } } }
assert.equal(extractYouTubeHomeContinuation(sectionToken), 'listed')
const appendedPage = { onResponseReceivedActions: [{ appendContinuationItemsAction: { continuationItems: [
  { musicShelfRenderer: { title: { simpleText: 'Songs' }, contents: [songRow('Appended', linked('Album', 'MPRE-x'), true)] } },
  continuationItem('page3'),
] } }] }
assert.deepEqual(parseYouTubeHomeFeed(appendedPage).map(item => item.items.map(entry => entry.title)), [['Appended']])
assert.equal(extractYouTubeHomeContinuation(appendedPage), 'page3')
const gridContinuation = parseYouTubeHomeShelfContinuation({ continuationContents: { gridContinuation: { items: [
  { musicTwoRowItemRenderer: { title: { simpleText: 'a' }, navigationEndpoint: { watchEndpoint: { videoId: 'a' } } } }, continuationItem('grid-next'),
] } } })
assert.deepEqual([gridContinuation.items.map(item => item.videoId), gridContinuation.continuation], [['a'], 'grid-next'])
assert.deepEqual(parseYouTubeHomeShelfContinuation({}), { items: [] })

console.log('youtube home layout tests passed')
