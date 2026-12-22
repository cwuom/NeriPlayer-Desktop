// 浏览器预览里的假播放引擎：不出声，只按时间推进位置，播放条、播放页和动效才能按播放中的样子查看
import { emit } from '@tauri-apps/api/event'

const TICK_MS = 200
/** 没有开局域网一起听时后端返回的状态 */
const IDLE_LAN = {
  phase: 'IDLE', room: null, selfId: null, hosting: false, address: '', port: 0, synced: false,
  rttMs: 0, nudgeMs: 0, error: null, preparing: false, receivedBytes: 0, totalBytes: 0, audioSuspended: false,
}
const LYRIC_LINES = [
  ['把 灯 调 暗 一 点 听 雨 落 在 窗 沿', 'Dim the light and hear the rain on the sill'],
  ['We keep the window open just to hear the evening', '开着窗，只为听见傍晚'],
  ['路 过 的 车 灯 像 慢 慢 翻 过 的 书 页', 'Headlights passing like pages slowly turned'],
  ['Every little sound becomes a place to stay', '每个细小的声音，都成了可以停留的地方'],
]
const LYRIC_LINE_MS = 3600

/** 逐字歌词加翻译：播放页最重的一种歌词，查看动效和性能都要有它 */
function sampleLyrics() {
  return Array.from({ length: 48 }, (_, index) => {
    const [text, translation] = LYRIC_LINES[index % LYRIC_LINES.length]
    const latin = /[a-z]/i.test(text)
    const parts = text.split(' ').map(word => latin ? `${word} ` : word)
    const startMs = index * LYRIC_LINE_MS
    const step = (LYRIC_LINE_MS - 400) / parts.length
    const words = parts.map((word, at) => ({ startMs: Math.round(startMs + at * step), durationMs: Math.round(step), text: word }))
    return { startMs, durationMs: LYRIC_LINE_MS, text: parts.join('').trim(), words, translation, roman: null }
  })
}

const engine = { playing: false, positionMs: 0, requestGeneration: 0, since: 0 }

const position = () => engine.positionMs + (engine.playing ? performance.now() - engine.since : 0)

function setPlaying(playing: boolean) {
  engine.positionMs = position()
  engine.since = performance.now()
  engine.playing = playing
  return null
}

function load(args: Record<string, unknown> | undefined) {
  Object.assign(engine, {
    playing: true, since: performance.now(),
    positionMs: Number(args?.startPositionMs ?? 0), requestGeneration: Number(args?.requestGeneration ?? 0),
  })
  // 0 表示不知道时长，播放器会用歌曲自带的
  return 0
}

setInterval(() => {
  if (engine.playing) void emit('player:position', { positionMs: position(), requestGeneration: engine.requestGeneration })
}, TICK_MS)

/** 处理不了的命令返回 undefined */
export function respondPlayer(cmd: string, args?: Record<string, unknown>): unknown {
  if (/^(play|crossfade)_(file|url)/.test(cmd)) return load(args)
  switch (cmd) {
    case 'pause':
    case 'pause_with_fade':
      return setPlaying(false)
    case 'resume':
    case 'resume_with_fade':
      return setPlaying(true)
    case 'seek':
      engine.positionMs = Number(args?.positionMs ?? 0)
      engine.since = performance.now()
      return null
    case 'get_player_state':
      return { is_playing: engine.playing, position_ms: position() }
    case 'get_netease_song_url':
      return { url: `https://preview.invalid/${String(args?.songId)}.mp3`, bitrate: 320_000, format: 'mp3', level: args?.quality, song_id: args?.songId }
    case 'lan_state':
      return IDLE_LAN
    case 'fetch_lyrics':
      return { source: 'preview', lines: sampleLyrics() }
  }
  return undefined
}
