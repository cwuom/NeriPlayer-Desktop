// 浏览器预览里的假播放引擎：不出声，只按时间推进位置，播放条、播放页和动效才能按播放中的样子查看
import { emit } from '@tauri-apps/api/event'

const TICK_MS = 200
/** 没有开局域网一起听时后端返回的状态 */
const IDLE_LAN = {
  phase: 'IDLE', room: null, selfId: null, hosting: false, address: '', port: 0, synced: false,
  rttMs: 0, nudgeMs: 0, error: null, preparing: false, receivedBytes: 0, totalBytes: 0, audioSuspended: false,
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
    case 'get_lyrics':
      return null
  }
  return undefined
}
