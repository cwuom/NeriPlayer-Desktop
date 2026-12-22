import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'

const transpile = async (path) => ts.transpileModule(await readFile(new URL(path, import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
}).outputText
const toDataUrl = code => `data:text/javascript;base64,${Buffer.from(code).toString('base64')}`
const referenceUrl = toDataUrl(await transpile('../src/modules/library/biliPlaylistReference.ts'))
const decimalIdUrl = toDataUrl(await transpile('../src/utils/compat/decimalId.ts'))
const compiled = (await transpile('../src/modules/library/homeContinue.ts'))
  .replace(`from './biliPlaylistReference'`, `from '${referenceUrl}'`)
  .replace(`from '@/utils/compat/decimalId'`, `from '${decimalIdUrl}'`)
const { normalizeContinuePlaylists, continuePlaylistRoute } =
  await import(`data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`)

const entry = (overrides = {}) => ({
  id: '1', source: 'netease', name: '歌单', coverUrl: '', trackCount: 3,
  lastOpenedAt: 100, openCount: 1, ...overrides,
})
const local = [{ id: 8, name: '当前歌单', cover_url: 'current.jpg', track_count: 7 }]
const items = normalizeContinuePlaylists([
  entry({ id: '4', lastOpenedAt: 80 }),
  entry({ id: '3', openCount: 2 }),
  entry({ id: '2', openCount: 2 }),
  entry({ id: '2', name: '更新的歌单', lastOpenedAt: 200 }),
  entry({ id: '8', source: 'local', name: '旧名字', trackCount: 1, lastOpenedAt: 300 }),
  entry({ id: '9', source: 'local' }),
  entry({ id: '5', trackCount: 0 }),
  entry({ id: '6', source: 'unknown' }),
  entry({ id: '7', source: 'youtubeMusic' }),
  null,
], local)
assert.deepEqual(items.map(item => item.id), ['8', '2', '3', '4'])
assert.equal(items[0].name, '当前歌单')
assert.equal(items[0].trackCount, 7)
assert.equal(items[0].coverUrl, 'current.jpg')
assert.equal(items[1].name, '更新的歌单')
assert.equal(normalizeContinuePlaylists(Array.from({ length: 20 }, (_, id) => entry({ id: String(id + 1) }))).length, 20)
assert.deepEqual(normalizeContinuePlaylists(null), [])
assert.deepEqual(normalizeContinuePlaylists([entry({ id: 'invalid', source: 'localArtist' })]), [])
assert.deepEqual(normalizeContinuePlaylists([entry({ id: '8', source: 'local' })], [{ ...local[0], track_count: 0 }]), [])

const largeIds = normalizeContinuePlaylists([
  entry({ id: '-9007199254740993', source: 'youtubeMusic', browseId: 'VL_one' }),
  entry({ id: '-9007199254740994', source: 'youtubeMusic', browseId: 'VL_two' }),
])
assert.deepEqual(largeIds.map(item => item.id), ['-9007199254740994', '-9007199254740993'])
assert.deepEqual(continuePlaylistRoute(largeIds[0]), { name: 'youtube-playlist', params: { browseId: 'VL_two' } })
assert.deepEqual(continuePlaylistRoute(entry({ source: 'youtubeMusic', playlistId: 'PL_original' })), {
  name: 'youtube-playlist', params: { browseId: 'VLPL_original' },
})
assert.deepEqual(continuePlaylistRoute(entry({ source: 'neteaseAlbum' })), { name: 'netease-album', params: { id: '1' } })
assert.deepEqual(continuePlaylistRoute(entry({ source: 'local', id: '8' })), { name: 'local-playlist', params: { id: '8' } })
assert.deepEqual(continuePlaylistRoute(entry({ source: 'localArtist', name: '歌手' })), { name: 'local-artist', params: { name: '歌手' } })
assert.deepEqual(continuePlaylistRoute(entry({ source: 'bili', id: '12', fid: '99' })), { name: 'bili-playlist', params: { mediaId: '12' } })
assert.equal(continuePlaylistRoute(entry({ source: 'youtubeMusic' })), null)
assert.equal(continuePlaylistRoute(entry({ source: 'bili', subtype: 'COLLECTION' })), null)
assert.deepEqual(continuePlaylistRoute(entry({ source: 'bili', id: '12', subtype: 'COLLECTION', mid: '42' })), {
  name: 'bili-playlist', params: { mediaId: '12' }, query: { kind: 'collection', mid: '42', name: '歌单', cover: '', count: '3' },
})
assert.deepEqual(continuePlaylistRoute(entry({ source: 'bili', id: '13', subtype: 'SERIES', mid: '42' })), {
  name: 'bili-playlist', params: { mediaId: '13' }, query: { kind: 'series', mid: '42', name: '歌单', cover: '', count: '3' },
})
assert.deepEqual(continuePlaylistRoute(entry({ source: 'bili', id: '14', subtype: 'COLLECTED_FAVORITE' })), {
  name: 'bili-playlist', params: { mediaId: '14' },
})
assert.equal(continuePlaylistRoute(entry({ source: 'bili', id: '15', subtype: 'UNKNOWN' })), null)
assert.equal(normalizeContinuePlaylists([entry({ id: '9007199254740993', source: 'local' })], [
  { id: '9007199254740993', name: '大 ID 歌单', track_count: 5 },
])[0].id, '9007199254740993')
console.log('Home continue playlist ordering, hydration, filtering and navigation fixtures passed')
