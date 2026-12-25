// 系统媒体控件上写什么可以由模组定，例如换成正在唱的那一句
import { onScopeDispose, shallowRef, watch } from 'vue'
import { shownTextOf, type ShownText } from '@/modules/mods/app/shownText'
import { lineReport } from '@/modules/mods/app/lyrics'
import { outputKind } from '@/modules/mods/app/signals'
import { firstHookAnswer } from '@/modules/mods/hooks'
import { usePlayerStore } from '@/stores/player'
import { publishMediaMetadata } from '@/stores/player/mediaMetadata'
import type { TrackInfo } from '@/types/track'
import { shareSong } from '../../songs'
import { answeringOf, rounds, whileWanted } from '../follow'
import { followLines } from './lyricEvents'

const HOOK = 'notification.text'

function writeShownText(): void {
  const player = usePlayerStore()
  const line = shallowRef({ line: null as string | null, translation: null as string | null })
  const begin = rounds()
  /** 控件上现在是谁写的字，换歌时播放器会写回原来的 */
  let written: string | undefined

  function write(song: TrackInfo, shown: ShownText | null): void {
    if (!shown && written !== song.id) return
    written = shown ? song.id : undefined
    publishMediaMetadata(song, shown ?? undefined)
  }

  /** 等回答的时候先留着现在的 */
  async function ask(): Promise<void> {
    const still = begin()
    const song = player.currentTrack
    if (!song || !player.isPlaying) return
    const question = { song: shareSong(song), ...line.value, output: outputKind(player.audioEffectsOutputDevice) }
    const shown = await firstHookAnswer(HOOK, question, (_, answer) => shownTextOf(answer))
    if (still()) write(song, shown)
  }

  followLines(({ lines, index, offsetMs }) => {
    const { text, translation } = lineReport(lines, index, offsetMs)
    if (text !== (line.value.line ?? '') || translation !== line.value.translation) line.value = { line: text || null, translation }
  })
  watch([
    () => player.currentTrack, line, () => player.isPlaying, () => outputKind(player.audioEffectsOutputDevice), () => answeringOf(HOOK),
  ], () => { void ask() }, { immediate: true })
  onScopeDispose(() => { if (player.currentTrack) write(player.currentTrack, null) })
}

export const showModText = (): void => whileWanted([HOOK], writeShownText)
