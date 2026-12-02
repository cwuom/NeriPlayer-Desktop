// 按视频标题书名号里的歌名自动搜到歌词后，请用户核对是否对应（#53）
import { extractQuotedSongTitle } from './lyricSearchTitle'

const STORAGE_KEY = 'neri:lyrics:auto-match-confirmed'
const MAX_CONFIRMED = 500

interface AutoLyricTrack {
  id: string
  title: string
}

/**
 * 需要核对时返回自动取词用的歌名，否则为 null。网易云、QQ 曲目按平台 ID 取词，
 * 不做书名号提取，也就没有「猜歌名」这一步
 */
export function autoLyricMatchTitle(
  track: AutoLyricTrack | null | undefined,
  playbackSource: string | null | undefined,
): string | null {
  if (!track || playbackSource === 'netease' || playbackSource === 'qq') return null
  return extractQuotedSongTitle(track.title)
}

function readConfirmed(): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) || '[]')
    return Array.isArray(parsed) ? parsed.filter((value): value is string => typeof value === 'string') : []
  } catch {
    return []
  }
}

export function isAutoLyricMatchConfirmed(trackId: string): boolean {
  return readConfirmed().includes(trackId)
}

/** 用户确认对应后不再询问；只留最近的若干条，免得无限增长 */
export function confirmAutoLyricMatch(trackId: string) {
  const next = [...readConfirmed().filter(id => id !== trackId), trackId].slice(-MAX_CONFIRMED)
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next))
  } catch {
    // 存储不可用时本次会话内仍由调用方隐藏提示
  }
}
