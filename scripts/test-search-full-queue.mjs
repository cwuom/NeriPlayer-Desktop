// 回归：歌单/歌手/最近播放页里先搜索再点歌，队列只剩搜索结果。
// 搜索只用来定位：点击后应按完整列表排队、从所点歌曲开始
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'

const views = {
  LocalPlaylistView: /const playlistTracks = shownTracks\.value\b/,
  NeteasePlaylistView: /player\.playAll\(shownTracks\.value, track\.id\)/,
  YouTubePlaylistView: /player\.playAll\(tracks\.value, track\.id\)/,
  BiliPlaylistView: /player\.playAll\(shownTracks\.value, track\.id\)/,
  LocalArtistView: /player\.playAll\(tracks\.value, track\.id\)/,
  NeteaseArtistView: /player\.playAll\(tracks\.value, track\.id\)/,
  RecentView: /const tracks = history\.entries\.map\(e => e\.track\)/,
}

for (const [name, expected] of Object.entries(views)) {
  const source = await readFile(new URL(`../src/views/${name}.vue`, import.meta.url), 'utf8')
  const playTrack = /function play(?:Track|Entry)\([^)]*\)[^{]*\{[\s\S]*?\n\}/.exec(source)?.[0]
  assert.ok(playTrack, `${name}: click handler not found`)
  assert.match(playTrack, expected, `${name}: clicking a track must queue the whole list`)
  assert.doesNotMatch(playTrack, /playAll\(filtered|= filtered(?:Tracks|Entries)\.value\s*$|filteredEntries\.value\.map/m, `${name}: queue must not be built from search results`)
}

// 这几页播放的是模组整理过的那份。它要来自完整的歌单，搜索结果又从它里面挑，不能反过来
for (const name of ['LocalPlaylistView', 'NeteasePlaylistView', 'BiliPlaylistView']) {
  const source = await readFile(new URL(`../src/views/${name}.vue`, import.meta.url), 'utf8')
  // 网易云页先留下排序前的那份，再从它排出显示的顺序，两步要连起来看
  const shown = /(?:const arrangedTracks = [\s\S]*?\n)?const shownTracks = [\s\S]*?\n(?=\n|const )/.exec(source)?.[0]
  assert.ok(shown, `${name}: the shown playlist not found`)
  if (shown.includes('arrangedTracks')) assert.match(shown, /shownTracks = playlistSort\.apply\(arrangedTracks\b/, `${name}: the sorted list must come from the arranged one`)
  assert.match(shown, /\btracks\b/, `${name}: the queue must come from the whole playlist`)
  assert.doesNotMatch(shown, /filtered|searchQuery/, `${name}: the queue must not depend on the search`)
}

console.log('search keeps full queue: ok')
