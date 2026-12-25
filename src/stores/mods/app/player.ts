// 模组看播放器和操作播放器。走的都是用户点按钮的那条路，一起听房间的限制同样有效
import { needFlag, needNumber, needText, oneOf } from '@/modules/mods/app/input'
import { lyricTexts } from '@/modules/mods/app/lyrics'
import { roundedVolume, VolumeGate } from '@/modules/mods/app/volume'
import { ModFailure } from '@/modules/mods/failure'
import type { ModAsk, ModInput, ModOperations } from '@/modules/mods/host'
import { numberOf } from '@/modules/mods/read'
import type { PlaybackLimit } from '@/modules/playback/playbackFailure'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { usePlayerStore } from '@/stores/player'
import { lanTakeover } from '@/stores/player/lanTakeover'
import type { RepeatMode, TrackInfo } from '@/types/track'
import { findSongs, shareSong, shareSongs } from '../songs'
import { askingMod, everySong, foundSongs, note } from './context'
import { StartedQueue } from './startedQueue'

const REPEAT_MODES: readonly RepeatMode[] = ['off', 'all', 'one']
const LYRICS_WAIT_MS = 10_000

/** 模组放的队列，不再拿去问 queue.transform */
export const startedQueue = new StartedQueue()

const queueIsRemote = (): boolean => !!lanTakeover()
/** 房间里的队列是大家的 */
export const queueIsShared = (): boolean => queueIsRemote() || useListenTogetherStore().isInSession

/** 正在放的这首有什么限制。没有时三项都是 null */
export function limitReport(limit: PlaybackLimit | null | undefined) {
  if (!limit) return { preview: null, reason: null, message: null }
  const { kind, preview, reason, message } = limit
  const { startMs = null, endMs = null } = preview ?? {}
  return { preview: kind === 'preview' ? { startMs, endMs } : null, reason, message }
}

/** 换歌时上一首的限制还在，要等新的地址到了才是这一首的 */
export function currentLimit(): PlaybackLimit | null {
  const player = usePlayerStore()
  return player.currentStreamUrl ? player.audioInfo?.limit ?? null : null
}

export function playerState(positionMs = usePlayerStore().livePositionMs()) {
  const player = usePlayerStore()
  const track = player.currentTrack
  return {
    song: track && shareSong(track),
    playing: player.isPlaying,
    positionMs: Math.max(0, Math.round(positionMs)),
    durationMs: Math.round(player.durationMs || track?.durationMs || 0),
    repeat: player.repeatMode,
    shuffle: player.shuffleEnabled,
    speed: player.playbackSpeed,
    ...limitReport(currentLimit()),
  }
}

function queueState() {
  const player = usePlayerStore()
  const index = player.queueIndex
  return { items: shareSongs(player.queue), index: index >= 0 && index < player.queue.length ? index : -1 }
}

/** 没有界面在看歌词时要先取，取完就放开 */
async function currentLyrics() {
  const player = usePlayerStore()
  if (!player.currentTrack) return null
  const lyrics = useCurrentLyricsStore()
  const release = lyrics.acquire()
  try {
    const deadline = Date.now() + LYRICS_WAIT_MS
    while (lyrics.loading && !lyrics.lines.length && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 100))
    return lyricTexts(lyrics.lines)
  } finally {
    release()
  }
}

/** 队列操作要等很久才有结果，或者根本没有结果，不让脚本等 */
function done(action: () => unknown): null {
  void action()
  return null
}

async function setRepeat(input: ModInput): Promise<null> {
  const wanted = oneOf(needText(input, 'mode'), REPEAT_MODES, 'repeat mode')
  const player = usePlayerStore()
  const lan = lanTakeover()
  if (lan) return done(() => lan.setMode(wanted, player.shuffleEnabled))
  for (let turn = 0; turn < REPEAT_MODES.length && player.repeatMode !== wanted; turn++) await player.toggleRepeatMode()
  return null
}

async function setShuffle(input: ModInput): Promise<null> {
  const wanted = needFlag(input, 'enabled')
  const player = usePlayerStore()
  if (player.shuffleEnabled !== wanted) await player.toggleShuffle()
  return null
}

async function setSpeed(input: ModInput): Promise<null> {
  const speed = needNumber(input, 'speed')
  if (speed < 0.25 || speed > 4) throw new ModFailure('speed must be between 0.25 and 4.0')
  await usePlayerStore().setSpeed(speed)
  return null
}

function seek(input: ModInput): null {
  const position = numberOf(input.positionMs)
  if (position === null) throw new ModFailure('invalid position')
  return done(() => usePlayerStore().seekTo(Math.max(0, position)))
}

function start(songs: TrackInfo[], index: number): boolean {
  startedQueue.mark(songs)
  const started = usePlayerStore().playAll(songs, songs[index].id, songs[index].playlistKey)
  if (!started) startedQueue.forget()
  return started
}

async function playSongs(input: ModInput, ask: ModAsk): Promise<null> {
  const songs = await foundSongs(ask, input)
  // 认不出来的歌会被跳过，前面少了几首，序号就要跟着往前挪
  const before = (input.songs as unknown[]).slice(0, Math.max(0, Math.trunc(numberOf(input.index) ?? 0)))
  const index = before.length ? (await findSongs(askingMod(ask), before, everySong)).filter(Boolean).length : 0
  start(songs, Math.min(index, songs.length - 1))
  return null
}

/** 房间不让改队列时，加歌的方法什么也不做也不报错，只能看队列变了没有。别的设备上的队列要过一会儿才变 */
function put(track: TrackInfo, add: (track: TrackInfo) => void): boolean {
  const player = usePlayerStore()
  const ids = () => player.queue.map(item => item.id).join('\n')
  const before = ids()
  add(track)
  return queueIsRemote() || ids() !== before
}

/** 排在下一首的要倒着加，最后加的那首离正在播放的最近 */
async function enqueue(input: ModInput, ask: ModAsk): Promise<number> {
  const next = needFlag(input, 'next')
  const songs = await foundSongs(ask, input)
  const player = usePlayerStore()
  if (!player.queue.length) {
    start(songs, 0)
    return queueIsRemote() ? songs.length : player.queue.length
  }
  if (next) return [...songs].reverse().filter(song => put(song, player.addToQueueNext)).length
  return songs.filter(song => put(song, track => player.addToQueueEnd(track))).length
}

function skipTo(input: ModInput): null {
  const index = needNumber(input, 'index')
  if (!Number.isInteger(index)) throw new ModFailure('missing argument: index')
  const player = usePlayerStore()
  if (index < 0 || index >= player.queue.length) throw new ModFailure(`the queue has no song ${index}`)
  return done(() => player.playQueueItem(index))
}

const volumeGate = new VolumeGate()

function setVolume(input: ModInput, { modId }: ModAsk): number {
  if (queueIsRemote()) throw new ModFailure('the music is playing on another device, its volume cannot be changed from a mod')
  const player = usePlayerStore()
  const before = player.volume
  const volume = volumeGate.next(modId, before, needNumber(input, 'value'))
  if (volume !== before) {
    void player.setVolume(volume)
    note(modId, `volume ${roundedVolume(before)} -> ${roundedVolume(volume)}`)
  }
  return roundedVolume(volume)
}

export const playerOperations: ModOperations = {
  'player.current': () => playerState(),
  'player.queue': queueState,
  'player.lyrics': currentLyrics,
  'player.play': () => done(() => usePlayerStore().resume()),
  'player.pause': () => done(() => usePlayerStore().pause()),
  'player.toggle': () => done(() => usePlayerStore().togglePlayPause()),
  'player.next': () => done(() => usePlayerStore().next(true)),
  'player.previous': () => done(() => usePlayerStore().previous()),
  'player.seek': seek,
  'player.repeat': setRepeat,
  'player.shuffle': setShuffle,
  'player.speed': setSpeed,
  'player.playSongs': playSongs,
  'player.enqueue': enqueue,
  'player.skipTo': skipTo,
  'player.volume': () => roundedVolume(usePlayerStore().volume),
  'player.setVolume': setVolume,
  // 桌面版的声音在后端里解码和播放，没有送出来给模组听
  'audio.listenState': () => ({ live: false, reason: 'unsupported' }),
}
