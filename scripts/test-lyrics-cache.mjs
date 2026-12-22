import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'
import { subtitle } from './bili-subtitle-test-loader.mjs'

const source = await readFile(new URL('../src/modules/lyrics/lyricsCache.ts', import.meta.url), 'utf8')
const compiled = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText

const store = new Map()
const calls = []
const persistentCache = {
  async getCachedValue(bucket, key) { calls.push(['get', bucket, key]); return store.get(key) ?? null },
  async setCachedValue(bucket, key, value) { calls.push(['set', bucket, key]); store.set(key, value) },
  async removeCachedValue(bucket, key) { calls.push(['remove', bucket, key]); store.delete(key) },
}
const lyricSources = new Map()
const lyricSource = {
  rememberLyricSource: (track, value) => { if (value) lyricSources.set(track.id, value); else lyricSources.delete(track.id) },
  lyricSourceOf: track => lyricSources.get(track.id) ?? null,
}
const exports = {}
new Function('require', 'exports', compiled)(name => {
  if (name === '@/modules/persistence/persistentCache') return persistentCache
  if (name === './lyricsRequest') return { lyricsIdentity: track => track.id }
  if (name === './lyricSource') return lyricSource
  if (name === './biliSubtitle') return subtitle
  throw new Error(`Unexpected lyrics cache dependency: ${name}`)
}, exports)

const lines = [{ startMs: 0, durationMs: 1000, words: [], text: 'hello' }]

const online = { id: 'netease:1', source: 'netease', title: 't', artist: 'a', album: '', durationMs: 1 }
await exports.saveCachedLyrics(online, lines)
assert.deepEqual((await exports.getCachedLyrics(online)).map(line => line.text), ['hello'])

// 歌词来源随缓存一起存：重启后读缓存，偏移量仍按 AMLL TTML 的默认算
lyricSource.rememberLyricSource(online, 'amll_ttml')
await exports.saveCachedLyrics(online, lines)
lyricSources.clear()
assert.equal((await exports.getCachedLyrics(online)).length, 1)
assert.equal(lyricSource.lyricSourceOf(online), 'amll_ttml')

// 改版前写下的缓存是纯数组：照常读出，来源记为未知
const legacy = { id: 'qq:legacy', source: 'qq', title: 't', artist: 'a', album: '', durationMs: 1 }
lyricSource.rememberLyricSource(legacy, 'lrclib')
store.set(`v5:${legacy.id}`, lines)
assert.deepEqual((await exports.getCachedLyrics(legacy)).map(line => line.text), ['hello'])
assert.equal(lyricSource.lyricSourceOf(legacy), null)

// 旧缓存可能漏掉中英文制作署名，升级后重新获取歌词
const stale = { id: 'netease:stale', source: 'netease', title: 't', artist: 'a', album: '', durationMs: 1 }
store.set(`v3:${stale.id}`, { source: 'netease', lines })
store.set(`v4:${stale.id}`, { source: 'netease', lines: [
  { ...lines[0], text: 'MIDI程序：韦伟' }, ...lines,
] })
assert.equal(await exports.getCachedLyrics(stale), null)

// 本地歌曲每次都重新读取歌词文件，不读也不写持久缓存
calls.length = 0
const local = { id: 'local:D:\\Music\\a.flac', source: 'local', title: 't', artist: 'a', album: '', durationMs: 1 }
await exports.saveCachedLyrics(local, lines)
assert.equal(await exports.getCachedLyrics(local), null)
assert.deepEqual(calls, [])

// B 站的副文件歌词跟随当前下载，用户保存的编辑仍可读回
const bili = { ...online, source: 'bilibili', id: 'bilibili:170001:22' }
await exports.saveCachedLyrics(bili, lines, 'local')
assert.equal(store.has(`v5:${bili.id}`), false)
await exports.saveCachedLyrics(bili, lines, 'LOCAL_EDIT')
assert.equal((await exports.readCachedLyrics(bili)).source, 'LOCAL_EDIT')
await exports.saveCachedLyrics(online, lines, 'local')
assert.equal((await exports.readCachedLyrics(online)).source, 'local')

// 网易云私人雷达歌单的详情缓存按账号 ID 区分，登录了还不知道 ID 时不用缓存；其余歌单键不变
const detailSource = await readFile(new URL('../src/modules/library/playlistDetailCache.ts', import.meta.url), 'utf8')
const detailCompiled = ts.transpileModule(detailSource, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText
const detail = {}
new Function('require', 'exports', detailCompiled)(name => {
  if (name === '@/modules/persistence/persistentCache') return persistentCache
  throw new Error(`Unexpected detail cache dependency: ${name}`)
}, detail)
const signedIn = accountId => ({ loggedIn: true, accountId })
const signedOut = { loggedIn: false, accountId: null }
const radarA = detail.neteasePlaylistCacheKey(5320167908, signedIn('1001'), true)
const radarB = detail.neteasePlaylistCacheKey(5320167908, signedIn('1002'), true)
assert.notEqual(radarA, radarB)
assert.doesNotMatch(radarA, /1001/)
assert.match(detail.neteasePlaylistCacheKey(5320167908, signedOut, true), /:guest$/)
// 旧版的账号段是昵称的哈希，没有昵称时是 public：别人的昵称正好等于这个账号 ID 也不能读到
for (const old of [detail.accountCacheScope('1001'), detail.accountCacheScope(null)]) {
  assert.ok(![radarA, detail.neteasePlaylistCacheKey(5320167908, signedOut, true)].some(key => key.endsWith(old)))
}
assert.equal(detail.neteasePlaylistCacheKey(5320167908, signedIn(null), true), null)
assert.equal(detail.neteasePlaylistCacheKey(5320167908, signedOut, false), null)
assert.equal(detail.neteasePlaylistCacheKey(5320167908, signedIn('1001'), false), radarA)
assert.equal(detail.neteasePlaylistCacheKey(42, signedOut, false), 'netease-playlist:42')
assert.equal(detail.playlistDetailCacheKey('netease-album', 5320167908), 'netease-album:5320167908')

console.log('lyrics cache tests passed')
