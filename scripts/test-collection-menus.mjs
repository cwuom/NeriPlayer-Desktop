import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'
import { loadSourceModules } from './source-module-loader.mjs'

async function plainModule(file) {
  const source = await readFile(new URL(`../src/${file}`, import.meta.url), 'utf8')
  const compiled = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
  }).outputText
  return import(`data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`)
}

async function functions(file, names, context) {
  const component = await readFile(new URL(`../src/${file}`, import.meta.url), 'utf8')
  const script = file.endsWith('.vue') ? component.match(/<script setup lang="ts">([\s\S]*?)<\/script>/)[1] : component
  const parsed = ts.createSourceFile('view.ts', script, ts.ScriptTarget.ES2022, true)
  const source = names.map(name => {
    const node = parsed.statements.find(item => ts.isFunctionDeclaration(item) && item.name?.text === name)
    assert.ok(node, `missing actual menu handler ${file}:${name}`)
    // 纯 TS 模块里的处理函数是导出声明，去掉 export 后与组件内函数同样求值
    return node.getText(parsed).replace(/^export\s+/, '')
  }).join('\n')
  const compiled = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText
  return new Function(...Object.keys(context), `${compiled}; return { ${names.join(',')} }`)(...Object.values(context))
}

const { collectionWebUrl } = await plainModule('utils/collectionLinks.ts')
assert.equal(collectionWebUrl('youtube', 'album', 'MPREb_demo'), '', 'an album browseId is not a web playlistId')
const bili = await plainModule('modules/library/biliPlaylistReference.ts')
// 右键菜单里模组能看到的那一项，用的是真的模块
const collections = Object.assign({}, ...Object.values(loadSourceModules([
  '@/modules/mods/app/collections', '@/modules/mods/source/collections', '@/modules/mods/source/favorites',
])))
const routed = [], menus = [], played = []
const event = { type: 'contextmenu' }
const router = { push: route => routed.push(route) }
const collectionMenuRef = { value: { open: (event, target) => menus.push(target) } }
const favoriteLinks = await functions('components/library/favoriteLinks.ts', ['favoriteRoute', 'favoriteWebUrl', 'biliPlaylistWebUrl'], {
  collectionWebUrl, ...bili, ...collections,
  isArtistFavoriteSource: source => ['neteaseArtist', 'biliArtist', 'youtubeMusicArtist'].includes(source),
  favoriteArtistRoute: favorite => ({ name: 'fixture-artist', params: { id: favorite.browseId || favorite.id } }),
})
const library = await functions('views/LibraryView.vue', ['openFavorite', 'openFavoriteMenu'], {
  router, collectionMenuRef, ...favoriteLinks, ...collections,
  toast: { show() { assert.fail('valid favorite routes must not produce an error') } }, t: key => key,
})
for (const favorite of [
  { source: 'netease', id: '123' }, { source: 'neteaseAlbum', id: '234' },
  { source: 'youtubeMusic', id: 'hash', browseId: 'VLPLdemo' },
  { source: 'bili', id: '345' },
  { source: 'bili', id: '456', browseId: 'bili-playlist/v1/COLLECTION/456/567' },
  { source: 'neteaseArtist', id: '678' },
  { source: 'youtubeMusicArtist', id: 'hash', browseId: 'UCdemo' },
  { source: 'unknown', id: '789' },
]) {
  library.openFavorite(favorite)
  library.openFavoriteMenu(event, favorite)
  assert.deepEqual(menus.at(-1).route, routed.at(-1), `right click preserves ${favorite.source} routing`)
}
assert.equal(menus[2].webUrl, 'https://music.youtube.com/playlist?list=PLdemo')
assert.equal(menus[4].webUrl, 'https://space.bilibili.com/567/lists/456?type=season')
assert.equal(menus[6].webUrl, 'https://music.youtube.com/channel/UCdemo')
assert.equal(menus[7].webUrl, undefined, 'local fallback collections do not invent external URLs')
assert.deepEqual(menus.slice(0, 8).map(({ subject }) => subject && `${subject.platform} ${subject.kind} ${subject.id}`), [
  'netease playlist 123', 'netease album 234', 'youtube playlist PLdemo', 'bilibili playlist 345',
  'bilibili playlist season:456', 'netease artist 678', 'youtube artist UCdemo', undefined,
], 'mods are told which collection the menu is about')

const modAlbum = { source: 'mod-album:com.example.a', id: '-1', browseId: 'x', name: '辑', subtitle: '林间', coverUrl: '', trackCount: 9 }
library.openFavorite(modAlbum)
library.openFavoriteMenu(event, modAlbum)
assert.deepEqual(routed.at(-1).params, { modId: 'com.example.a', kind: 'album', id: 'x' }, 'collections of a mod open its own page')
assert.deepEqual(menus.at(-1).route, routed.at(-1))
assert.deepEqual([menus.at(-1).webUrl, menus.at(-1).subject.platform], [undefined, 'com.example.a'])

const resolvedAlbum = { source: 'youtubeMusic', id: 'album-hash', browseId: 'MPREb_demo', playlistId: 'OLAK5uy_demo' }
library.openFavorite(resolvedAlbum)
library.openFavoriteMenu(event, resolvedAlbum)
assert.deepEqual(menus.at(-1).route, routed.at(-1), 'resolved albums keep the browse route')
assert.equal(menus.at(-1).webUrl, 'https://music.youtube.com/playlist?list=OLAK5uy_demo', 'resolved album links use the available playlist identity')

const artist = await functions('views/YouTubeArtistView.vue', ['collectionRoute', 'openItem', 'openCollectionMenu'], {
  router, collectionMenuRef, collectionWebUrl, ...collections,
  playSection: (section, item) => played.push(item),
  openTrackMenu: (event, section, item) => played.push(item),
})
for (const kind of ['artist', 'playlist', 'album']) {
  const item = { kind, browseId: kind === 'artist' ? 'UCdemo' : kind === 'album' ? 'MPREb_demo' : 'VLPLdemo', title: 'Title', coverUrl: '', subtitle: '' }
  artist.openItem({}, item)
  artist.openCollectionMenu(event, {}, item)
  assert.deepEqual(menus.at(-1).route, routed.at(-1))
}
const video = { kind: 'video', videoId: 'song1' }
artist.openItem({}, video)
artist.openCollectionMenu(event, {}, video)
assert.deepEqual(played, [video, video], 'videos use track operations instead of collection routes')

const { homeFeedItemToTrack, youtubeHomeItemKind } = await plainModule('modules/youtube/youtubeHomeLayout.ts')
const shelf = await functions('views/ExploreView.vue', ['youtubeShelfTarget', 'openYoutubeShelfMenu', 'goToYoutubeShelfItem'], {
  router, collectionMenuRef, collectionWebUrl, homeFeedItemToTrack, youtubeHomeItemKind, ...collections,
  trackMenuRef: { value: { open: (event, track) => played.push(track) } },
  player: { play: track => played.push(track) },
})
const song = { videoId: 'loaded', title: 'Song', subtitle: 'Song • Artist • 42 views', durationMs: 9000, coverUrl: '' }
shelf.goToYoutubeShelfItem(song, 'Shelf')
shelf.openYoutubeShelfMenu(event, song, 'Shelf')
assert.deepEqual(played.at(-1), played.at(-2), 'shelf clicks and menus share complete track metadata')
assert.equal(played.at(-1).durationMs, 9000)
assert.deepEqual([played.at(-1).artist, played.at(-1).album], ['Artist', 'Shelf'], 'shelf songs split the subtitle like the home feed')
const shelfArtist = { browseId: 'UCdemo', pageType: 'MUSIC_PAGE_TYPE_ARTIST', title: 'Artist', subtitle: '', coverUrl: '' }
shelf.goToYoutubeShelfItem(shelfArtist, 'Shelf')
shelf.openYoutubeShelfMenu(event, shelfArtist, 'Shelf')
assert.equal(routed.at(-1).name, 'youtube-artist', 'artist shelf cards open the artist page')
assert.deepEqual(menus.at(-1).route, routed.at(-1), 'artist shelf clicks and menus share their destination')
assert.equal(menus.at(-1).webUrl, 'https://music.youtube.com/channel/UCdemo')
const exploreResults = await functions('views/ExploreView.vue', ['collectionName', 'collectionRoute', 'openCollection', 'exploreCollection', 'openResultMenu'], {
  router, collectionMenuRef, collectionWebUrl, ...bili, ...collections, biliPlaylistWebUrl: favoriteLinks.biliPlaylistWebUrl,
  t: (key, values) => `${key}:${values?.id}`,
  songToTrack: item => item, trackMenuRef: { value: { open: () => assert.fail('collections use the collection menu') } },
})
// 合集分享链接解析出的合集按 UP 主空间归档打开，普通收藏夹仍走收藏夹详情
const season = { kind: 'playlist', platform: 'bilibili', id: '3001', name: '合集', cover_url: 'https://i0.hdslb.com/s.jpg', track_count: 9, subtitle: 'UP', collection_mid: 43 }
exploreResults.openCollection(season)
exploreResults.openResultMenu(event, season)
assert.deepEqual(routed.at(-1), {
  name: 'bili-playlist', params: { mediaId: '3001' },
  query: { kind: 'collection', mid: '43', name: '合集', cover: 'https://i0.hdslb.com/s.jpg', count: '9', uploader: 'UP' },
})
assert.deepEqual(menus.at(-1).route, routed.at(-1))
assert.equal(menus.at(-1).webUrl, 'https://space.bilibili.com/43/lists/3001?type=season')
// 合集元数据缺名称时详情页要有兜底名，否则收藏按钮一直不可用；普通收藏夹不起兜底名
exploreResults.openCollection({ ...season, name: '' })
assert.equal(routed.at(-1).query.name, 'explore.link_bili_playlist_fallback:3001')
assert.equal(exploreResults.collectionName({ ...season, name: '' }), 'explore.link_bili_playlist_fallback:3001')
assert.equal(exploreResults.collectionName({ ...season, collection_mid: undefined, name: '' }), '')
const folder = { kind: 'playlist', platform: 'bilibili', id: '99', name: '收藏夹', cover_url: null, track_count: 1, subtitle: '' }
exploreResults.openCollection(folder)
exploreResults.openResultMenu(event, folder)
assert.deepEqual(routed.at(-1), { name: 'bili-playlist', params: { mediaId: '99' } })
assert.equal(menus.at(-1).webUrl, 'https://www.bilibili.com/medialist/detail/ml99')
console.log('favorite, creator and discovery collection menu routing tests passed')
