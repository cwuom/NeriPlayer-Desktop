// 整首歌词导出成别的播放器也能放的逐字 LRC；格式与 Android 一致，由后端写成
import { invoke } from '@tauri-apps/api/core'
import type { LyricLine, TrackInfo } from '@/types/track'

/** 本地歌曲用音频文件名，放回音频旁边就能被认出来；其余用歌名（对齐 Android lyricLrcFileName） */
export function lyricLrcFileName(track: Pick<TrackInfo, 'title' | 'source' | 'audioUrl'>): string {
  const audioName = track.source === 'local' ? track.audioUrl.split(/[\\/]/).pop()?.replace(/\.[^.]*$/, '') : ''
  const name = (audioName?.trim() ? audioName : track.title)
    .replace(/[\\/:*?"<>|\p{Cc}]/gu, '-')
    .replace(/^[ .-]+|[ .-]+$/g, '')
  return `${name || 'lyrics'}.lrc`
}

const wholeMs = (value: number): number => Math.max(0, Math.round(value) || 0)

/** 弹出保存对话框写入整首歌词；取消时返回 false，写不成时抛错，原来的同名文件不变 */
export async function exportLyricsAsLrc(
  track: Pick<TrackInfo, 'title' | 'source' | 'audioUrl'>, lines: readonly LyricLine[], offsetMs: number,
): Promise<boolean> {
  const { save } = await import('@tauri-apps/plugin-dialog')
  const path = await save({ defaultPath: lyricLrcFileName(track), filters: [{ name: 'LRC', extensions: ['lrc'] }] })
  if (!path) return false
  await invoke('export_lyrics_lrc', {
    path,
    offsetMs: Math.round(offsetMs),
    lines: lines.map(line => ({
      start_ms: wholeMs(line.startMs),
      duration_ms: wholeMs(line.durationMs),
      text: line.text,
      words: line.words.map(word => ({ start_ms: wholeMs(word.startMs), duration_ms: wholeMs(word.durationMs), text: word.text })),
    })),
  })
  return true
}
