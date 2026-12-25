// 模组和歌词之间的接口，真正去问模组的代码在 `@/stores/mods/lyrics`。没有接上时什么也不做
import { shallowRef } from 'vue'
import type { LyricLine } from '@/types/track'
import type { AutomaticLyricsTrack, FetchedLyrics } from './lyricsFetch'

export interface ModLyricsPort {
  /** 模组歌曲自己的歌词，没有时是 null */
  fetch(track: AutomaticLyricsTrack): Promise<FetchedLyrics | null>
  /** 任何歌词显示以前都可以改，没有改时是 null */
  change(track: AutomaticLyricsTrack, lines: readonly LyricLine[]): Promise<LyricLine[] | null>
  /** 哪几个模组的哪一版、哪套设置会改歌词，没有时是空的。变了就要重新问 */
  changers(): string
}

const port = shallowRef<ModLyricsPort | null>(null)

export function setModLyrics(value: ModLyricsPort | null): void {
  port.value = value
}

export const modLyrics = (): ModLyricsPort | null => port.value
