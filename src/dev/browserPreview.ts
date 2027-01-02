// 仅开发模式下、在普通浏览器（非 Tauri）里打开时加载：模拟窗口与 IPC，
// 让界面能在浏览器里完整渲染，便于做 UI 调整和多尺寸检查。生产构建不会引入本文件。
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks'
import { sampleCover } from './previewCovers'
import { respondNeural } from './previewNeural'
import { respondPlayer } from './previewPlayer'
import { respondMods } from './previewMods'
import { respondServer } from './previewServer'

const SAMPLE_TITLES = [
  '夜に駆ける', 'Blue Hour', '晴天', 'Lemon', 'Wonderwall', '稻香', 'Clair de Lune', 'Shape of You',
  '紅蓮華', '起风了', 'Nightcall', 'Golden Hour', '可能否', 'Merry-Go-Round', 'Feather', '春日影',
]
const SAMPLE_ARTISTS = ['YOASOBI', 'TXT', '周杰伦', '米津玄師', 'Oasis', 'Debussy', 'Kavinsky', 'JVKE', '木小雅', '久石譲']

function sampleTracks(count: number) {
  return Array.from({ length: count }, (_, index) => ({
    id: `preview-${index}`,
    title: SAMPLE_TITLES[index % SAMPLE_TITLES.length],
    artist: SAMPLE_ARTISTS[index % SAMPLE_ARTISTS.length],
    album: `Album ${index % 7}`,
    duration_ms: 150_000 + index * 7_000,
    cover_url: sampleCover(index),
    url: '',
    source: 'local',
    added_at: Date.now() - index * 86_400_000,
    file_modified_ms: Date.now() - index * 86_400_000,
  }))
}

function samplePlaylists() {
  return ['通勤路上', '深夜循环', 'Lo-fi 学习', '收藏的 J-Pop'].map((name, index) => ({
    id: String(index + 1),
    name,
    track_count: 12 + index * 9,
    trackCount: 12 + index * 9,
    cover_url: sampleCover(index + 2),
    coverUrl: sampleCover(index + 2),
    created_at: Date.now() - index * 3_600_000,
  }))
}

/** 最近打开过的歌单，本地与平台混排 */
function samplePlaylistUsage() {
  return [
    { source: 'local', id: '1' }, { source: 'netease', id: '901', name: '城市夜行', trackCount: 40 },
    { source: 'local', id: '3' }, { source: 'neteaseAlbum', id: '902', name: 'Ambient Works', trackCount: 11 },
    { source: 'netease', id: '903', name: '雨天的 Lo-fi，适合一个人慢慢听', trackCount: 43 }, { source: 'local', id: '2' },
  ].map((playlist, index) => ({
    ...playlist, coverUrl: sampleCover(index + 1), lastOpenedAt: Date.now() - index * 3_600_000, openCount: 6 - index,
  }))
}

/** 每三首留一首没听过的，次数和时长的先后不一样 */
function samplePlays(index: number) {
  if (index % 3 === 2) return null
  const playCount = (index * 7) % 23 + 1
  return { playCount, totalListenMs: playCount * (120_000 + index * 9_000), lastPlayedAt: Date.now() - index * 5 * 3_600_000 }
}

function neteaseSongs(count: number) {
  return Array.from({ length: count }, (_, index) => ({
    id: 1000 + index,
    name: SAMPLE_TITLES[index % SAMPLE_TITLES.length],
    ar: [{ name: SAMPLE_ARTISTS[index % SAMPLE_ARTISTS.length] }],
    al: { name: `Album ${index % 7}`, picUrl: sampleCover(index) },
    dt: 180_000 + index * 5_000,
  }))
}

function neteasePlaylists(count: number) {
  const names = ['城市夜行', '雨天的 Lo-fi', '日系清新', '独立摇滚精选', '钢琴与白噪音', '复古合成器', '华语经典', '动漫原声']
  return Array.from({ length: count }, (_, index) => ({
    id: 2000 + index,
    name: names[index % names.length],
    picUrl: sampleCover(index + 3),
    trackCount: 40 + index * 3,
    playCount: 120_000 * (index + 1),
  }))
}

/** 歌单详情：名称和封面与首页卡片对得上；晚一点才返回，看得到加载中的样子 */
async function neteasePlaylistDetail(id: number): Promise<unknown> {
  await new Promise(resolve => setTimeout(resolve, 350))
  const playlist = neteasePlaylists(36).find(item => item.id === id)
  const usage = samplePlaylistUsage().find(item => item.id === String(id))
  return {
    code: 200,
    playlist: {
      name: playlist?.name ?? usage?.name ?? '示例歌单', coverImgUrl: playlist?.picUrl ?? usage?.coverUrl ?? sampleCover(0),
      trackCount: 24, playCount: playlist?.playCount ?? 86_000, creator: { nickname: 'Preview' },
      description: '夜里开车时听的歌。慢一点，留一点空白。', tracks: neteaseSongs(24),
      trackIds: neteaseSongs(24).map((song, index) => ({ id: song.id, at: Date.now() - (index * 7 % 24) * 86_400_000 })),
    },
  }
}

function homeSection(args: Record<string, unknown> | undefined): unknown {
  const source = String(args?.source ?? '')
  const full = Number(args?.limit ?? 30) > 30
  if (source === 'daily_recommend') return dailyRecommend(0)
  const songSections = ['personal_radar', 'top_soaring', 'personalized_new_songs', 'top_hot', 'top_new']
  if (songSections.includes(source)) return { code: 200, result: neteaseSongs(full ? 40 : 12) }
  return { code: 200, result: neteasePlaylists(full ? 36 : 10) }
}

/** 第 daysAgo 天的日推；每三首带一条推荐理由 */
function dailyRecommend(daysAgo: number): unknown {
  const reasons = ['根据你常听的歌曲推荐', '超 80% 人播放', '小众佳作']
  const songs = neteaseSongs(30).map(song => ({ ...song, id: song.id + daysAgo * 100 }))
  return {
    code: 200,
    data: {
      dailySongs: daysAgo % 2 ? songs.reverse() : songs,
      recommendReasons: songs.flatMap((song, index) => index % 3 ? [] : [{ songId: song.id, reason: reasons[index / 3 % reasons.length] }]),
    },
  }
}

const PREVIEW_HISTORY_DATES = ['2026-12-20', '2026-12-18', '2026-12-15', '2026-12-11', '2026-12-07']

// 每次给 3 首没给过的歌；延迟一会儿，看得到「正在准备」的状态
let previewRoamingId = 6000
async function roamingSongs(): Promise<unknown> {
  await new Promise(resolve => setTimeout(resolve, 700))
  previewRoamingId += 3
  return { code: 200, data: neteaseSongs(16).slice(previewRoamingId / 3 % 13).slice(0, 3).map((song, index) => ({ ...song, id: previewRoamingId + index })) }
}

const STAT_PERIOD_SIZES = { day: 4, week: 9, month: 15, year: 21, all: 24 } as const
const STAT_PERIOD_SCALE = { day: 0.08, week: 0.22, month: 0.45, year: 0.8, all: 1 } as const

// 统计页预览：按时间范围从同一批曲目里截取，范围越大曲目越多、时长越长
/** 最近一个月里每天听了几首，封面用真的地址，模组的页面才画得出来 */
function playbackHistory() {
  const row = (track: ReturnType<typeof sampleTracks>[number], playCount: number, lastPlayedAt: number) => ({
    identityKey: track.id, name: track.title, artist: track.artist, album: track.album, albumId: '', coverUrl: track.cover_url,
    totalListenMs: playCount * 200_000, playCount, lastPlayedAt, firstPlayedAt: lastPlayedAt - playCount * 86_400_000,
  })
  const today = new Date().setHours(0, 0, 0, 0)
  const tracks = sampleTracks(16)
  return {
    stats: tracks.map((track, index) => row(track, 40 - index * 2, Date.now() - index * (index > 11 ? 8 : 1) * 86_400_000)),
    days: Array.from({ length: 30 }, (_, day) => tracks.slice(day % 5, day % 5 + 4 + day % 4)
      .map((track, index) => ({ ...row(track, 1 + (index + day) % 3, today - day * 86_400_000 + (9 + index) * 3_600_000), dayStartAt: today - day * 86_400_000 }))).flat(),
    hourListenMs: Array.from({ length: 24 }, (_, hour) => Math.max(0, Math.round(Math.sin((hour - 6) / 24 * Math.PI * 2 - 1) * 9e6 + 6e6))),
  }
}

function playbackStatsOverview() {
  const now = Date.now()
  return (Object.keys(STAT_PERIOD_SIZES) as Array<keyof typeof STAT_PERIOD_SIZES>).map((period) => {
    const scale = STAT_PERIOD_SCALE[period]
    const items = Array.from({ length: STAT_PERIOD_SIZES[period] }, (_, index) => {
      const playCount = Math.max(1, Math.round((48 - index * 1.9) * scale))
      const artist = index % 5 === 1
        ? `${SAMPLE_ARTISTS[index % SAMPLE_ARTISTS.length]} / ${SAMPLE_ARTISTS[(index + 3) % SAMPLE_ARTISTS.length]}`
        : SAMPLE_ARTISTS[index % SAMPLE_ARTISTS.length]
      return {
        identityKey: `preview|netease|${3000 + index}`,
        id: String(3000 + index),
        name: SAMPLE_TITLES[index % SAMPLE_TITLES.length],
        artist,
        album: `Album ${index % 7}`,
        albumId: String(100 + (index % 7)),
        coverUrl: sampleCover(index),
        mediaUri: null,
        durationMs: 180_000 + index * 6_000,
        totalListenMs: Math.round(playCount * (150_000 + ((index * 37_000) % 90_000))),
        playCount,
        lastPlayedAt: now - index * 3_600_000 * (period === 'day' ? 1 : 9),
        firstPlayedAt: now - (index + 1) * 86_400_000 * 11,
      }
    }).sort((left, right) => right.playCount - left.playCount || right.totalListenMs - left.totalListenMs)
    return {
      period,
      totalPlayCount: items.reduce((sum, item) => sum + item.playCount, 0),
      totalListenMs: items.reduce((sum, item) => sum + item.totalListenMs, 0),
      trackCount: items.length,
      items,
    }
  })
}

// 探索页 B 站分类搜索预览：歌曲 / 视频为整段视频行，创作者为圆头像行
function exploreSearch(args: Record<string, unknown> | undefined): unknown {
  if (args?.platform !== 'bilibili') return { items: [], has_more: false }
  const page = Number(args.page) || 1
  if (args.kind === 'creators') {
    const fans = [1_234_567, 89_000, 4_321, 560, 12]
    return {
      items: fans.map((count, index) => ({
        kind: 'artist', platform: 'bilibili', id: String(1000 * page + index),
        name: `${SAMPLE_ARTISTS[(index + page) % SAMPLE_ARTISTS.length]} 官方频道`, cover_url: sampleCover(index),
        subtitle: '', follower_count: count, video_count: 10 + index * 37,
      })),
      has_more: page < 2,
    }
  }
  return {
    items: Array.from({ length: 10 }, (_, index) => ({
      kind: 'song', id: `bilibili:BVpreview${args.kind}${page}${index}`,
      title: `${SAMPLE_TITLES[index % SAMPLE_TITLES.length]}${args.kind === 'videos' ? ' 现场版' : ''}`,
      artist: SAMPLE_ARTISTS[index % SAMPLE_ARTISTS.length], album: '', duration_ms: 200_000 + index * 9_000,
      source: 'bilibili', cover_url: sampleCover(index + 1),
    })),
    has_more: page < 2,
  }
}

const SAMPLE_MOODS = [
  ['energetic', 'euphoric'], ['calm', 'dreamy', 'relaxed'], ['longing', 'sad'], ['sad', 'heartbroken'], ['confident'],
  ['healing', 'happy'], ['lonely', 'melancholy'], ['romantic', 'sweet', 'happy'], ['passionate', 'tense'],
]
const SAMPLE_TAGS = ['流行', '日语', '华语', '古典', '合成器']

/** 每隔几首留一首没识别的，覆盖率才看得出区别 */
function sampleTrackMoods(identityKeys: string[]) {
  return Object.fromEntries(identityKeys.flatMap((key, index) => {
    if (index % 6 === 5) return []
    const moods = SAMPLE_MOODS[index % SAMPLE_MOODS.length]
    const total = moods.length * (moods.length + 1) / 2
    return [[key, {
      moods: moods.map((mood, rank) => ({ mood, weight: (moods.length - rank) / total })),
      tags: [SAMPLE_TAGS[index % SAMPLE_TAGS.length]],
      bpm: 96,
      source: 'netease',
      supplement: null,
    }]]
  }))
}

// 浏览器预览没有 Windows 的 WebView2，按 Windows 的样子给出渲染方式，设置页才看得到这一项；
// 想看自动切换后的说明，先在控制台 localStorage.setItem('preview:graphics-notice', 'recovery')
let previewGraphics = {
  supported: true,
  savedMode: 'auto',
  savedOrigin: null as string | null,
  activeMode: 'auto',
  activeOrigin: 'default',
  lastFailure: null,
}

// 开机自启的登记在系统里，浏览器预览只在内存里记着开关，设置页才看得到这一项
let previewAutostart = { supported: true, enabled: false }

function takePreviewGraphicsNotice(): string | null {
  const notice = localStorage.getItem('preview:graphics-notice')
  localStorage.removeItem('preview:graphics-notice')
  return notice
}

// 想看网易云登录后才有的入口（如每日推荐、私人漫游、心动模式），先在控制台 localStorage.setItem('preview:netease-login', '1')
function previewAuthStatus() {
  const account = (platform: string, loggedIn: boolean) => ({
    platform, logged_in: loggedIn, account_id: loggedIn && platform !== 'youtube' ? '1' : null, nickname: loggedIn ? 'Preview' : null, avatar_url: null,
  })
  const netease = localStorage.getItem('preview:netease-login') === '1'
  return { netease: account('netease', netease), bilibili: account('bilibili', false), youtube: account('youtube', false) }
}

function heartbeatSongs(args?: Record<string, unknown>) {
  const excluded = new Set(Array.isArray(args?.excludeIds) ? args.excludeIds : [])
  const songs = neteaseSongs(40).map(song => ({ ...song, id: song.id + 500 })).filter(song => !excluded.has(song.id))
  return { status: 'ok', songs: songs.slice(0, Number(args?.limit ?? 30)) }
}

function respond(cmd: string, args?: Record<string, unknown>): unknown {
  const handled = respondPlayer(cmd, args) ?? respondServer(cmd, args) ?? respondMods(cmd, args)
  if (handled !== undefined) return handled
  const neural = respondNeural(cmd, args)
  if (neural !== undefined) return neural
  switch (cmd) {
    case 'check_auth_status':
      return previewAuthStatus()
    case 'get_netease_heartbeat_songs':
      return heartbeatSongs(args)
    case 'get_local_lyrics_api_status':
      return { port: 47832, error: null }
    case 'get_local_lyrics_api_token':
      return 'browser-preview-token'
    case 'get_graphics_status':
      return previewGraphics
    case 'set_graphics_mode':
      previewGraphics = { ...previewGraphics, savedMode: String(args?.mode ?? 'auto'), savedOrigin: 'user' }
      return previewGraphics
    case 'take_graphics_notice':
      return takePreviewGraphicsNotice()
    case 'get_autostart_status':
      return previewAutostart
    case 'set_autostart_enabled':
      previewAutostart = { ...previewAutostart, enabled: args?.enabled === true }
      return previewAutostart
    case 'explore_search':
      return exploreSearch(args)
    case 'get_netease_home_section':
      return homeSection(args)
    case 'get_netease_sync_playlists':
      return neteasePlaylists(24).map(({ id, name, trackCount }) => ({ id, name, trackCount }))
    case 'get_netease_playlist_detail':
      return neteasePlaylistDetail(Number(args?.playlistId))
    case 'get_netease_daily_history_dates':
      return { code: 200, data: { dates: PREVIEW_HISTORY_DATES } }
    case 'get_netease_daily_history_songs':
      return dailyRecommend(PREVIEW_HISTORY_DATES.indexOf(String(args?.date)) + 1)
    case 'get_netease_roaming_songs':
      return roamingSongs()
    case 'get_settings':
      throw new Error('preview: settings come from localStorage')
    case 'ui_scale_supported':
      return false
    case 'local_library_snapshot':
      return { folders: [{ path: '/Users/preview/Music' }], tracks: sampleTracks(24), scanning: false, skipped: [] }
    case 'list_playlists':
    case 'get_home_local_playlists':
      return samplePlaylists()
    case 'get_local_playlist_tracks':
      return sampleTracks(16)
    case 'get_playlist_tracks':
      return sampleTracks(18).map(track => ({ ...track, durationMs: track.duration_ms, coverUrl: track.cover_url, audioUrl: track.url }))
    case 'get_playlist_usage_stats':
      return samplePlaylistUsage()
    case 'load_user_data_snapshot':
      return null
    case 'get_playback_stats_overview':
      return playbackStatsOverview()
    case 'query_playback_history':
      return playbackHistory()
    case 'get_track_playback_stat':
      return playbackStatsOverview().find(summary => summary.period === 'all')?.items[0] ?? null
    case 'get_tracks_playback_plays':
      return Array.isArray(args?.tracks) ? args.tracks.map((_, index) => samplePlays(index)) : []
    case 'get_song_analysis':
      return null
    case 'get_track_moods':
      return sampleTrackMoods(Array.isArray(args?.identityKeys) ? args.identityKeys : [])
    case 'backfill_track_moods':
      return { asked: 0, updated: 0, remaining: 0, failedKeys: [] }
  }
  if (cmd.startsWith('plugin:window|') || cmd.startsWith('plugin:webview|')) return null
  if (/^(list|search|get_.*s$|load_.*s$)/.test(cmd)) return []
  return null
}

export function installBrowserPreview() {
  mockWindows('main')
  mockIPC((cmd, args) => respond(cmd, args as Record<string, unknown> | undefined), { shouldMockEvents: true })
}
