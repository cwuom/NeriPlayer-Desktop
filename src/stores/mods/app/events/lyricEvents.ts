// 正在唱的那一行说给模组听
import { onScopeDispose, watch } from 'vue'
import { lineAt, lineReport, untilNextLine } from '@/modules/mods/app/lyrics'
import { emitHook } from '@/modules/mods/hooks'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useLyricOffsetStore } from '@/stores/lyricOffset'
import { usePlayerStore } from '@/stores/player'
import type { LyricLine, TrackInfo } from '@/types/track'
import { shareSong } from '../../songs'
import { whileWanted } from '../follow'

const HOOKS = ['lyrics.line', 'lyrics.word']
/** 定时器会走偏，隔这么久对一次位置 */
const MAX_WAIT_MS = 5_000
const MIN_WAIT_MS = 20

export interface SungPlace {
  song: TrackInfo
  lines: readonly LyricLine[]
  /** 在唱第几行，还没开始是 -1 */
  index: number
  offsetMs: number
  positionMs: number
  playing: boolean
  speed: number
}

/** 换行、拖动、暂停和变速时说一次，两次之间不醒。有人跟着时应用会为每首歌加载歌词 */
export function followLines(act: (place: SungPlace) => void): void {
  const player = usePlayerStore()
  const lyrics = useCurrentLyricsStore()
  const offsets = useLyricOffsetStore()
  onScopeDispose(lyrics.acquire())
  let timer: ReturnType<typeof setTimeout> | undefined
  onScopeDispose(() => clearTimeout(timer))
  let told = ''

  function look(revision: string): void {
    clearTimeout(timer)
    const { currentTrack: song, isPlaying: playing, playbackSpeed: speed } = player
    if (!song) return
    const { lines } = lyrics
    const offsetMs = offsets.effectiveOffsetMs(song)
    const positionMs = player.livePositionMs()
    const index = lineAt(lines, positionMs + offsetMs)
    const now = `${revision}|${index}`
    if (now !== told) {
      told = now
      act({ song, lines, index, offsetMs, positionMs, playing, speed })
    }
    const wait = untilNextLine(lines, index, positionMs + offsetMs)
    if (playing && wait !== null) timer = setTimeout(look, Math.min(MAX_WAIT_MS, Math.max(MIN_WAIT_MS, wait / speed)), revision)
  }

  let changes = 0
  watch([
    () => player.currentTrack?.id, () => lyrics.lines, () => player.isPlaying, () => player.playbackSpeed, () => player.lastSeekCommand,
    () => player.currentTrack && offsets.effectiveOffsetMs(player.currentTrack),
  ], () => look(String(++changes)), { immediate: true })
}

function tellLines(): void {
  followLines(({ song, lines, index, offsetMs, positionMs, playing, speed }) => {
    const report = {
      song: shareSong(song), ...lineReport(lines, index, offsetMs), playing, positionMs: Math.round(positionMs), speed, sentAt: Date.now(),
    }
    HOOKS.forEach(hook => emitHook(hook, report))
  })
}

export const tellLyrics = (): void => whileWanted(HOOKS, tellLines)
