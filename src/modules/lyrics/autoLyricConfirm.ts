// 按视频标题书名号里的歌名自动搜到歌词后，请用户核对是否对应（#53）
import { reactive } from 'vue'
import { extractQuotedSongTitle } from './lyricSearchTitle'

const STORAGE_KEY = 'neri:lyrics:auto-match-confirmed'
const MAX_CONFIRMED = 500
// 本次运行里已确认或关掉的曲目。放在模块里：正在播放页收起时整个组件会卸载
const handledThisRun = reactive(new Set<string>())
// 音频旁的歌词文件、YouTube 视频自带的歌词、字幕、用户编辑都不是按歌名猜的
const NON_GUESSED_SOURCES = new Set(['local', 'localedit', 'youtube', 'bilibilicc'])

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

/** 歌词来源是不是按歌名搜来的；旧缓存没记来源时按自动搜索处理 */
export function isGuessedLyricSource(source: string | null | undefined): boolean {
  return !NON_GUESSED_SOURCES.has((source ?? '').toLowerCase().replace(/_/g, ''))
}

function readConfirmed(): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) || '[]')
    return Array.isArray(parsed) ? parsed.filter((value): value is string => typeof value === 'string') : []
  } catch {
    return []
  }
}

/** 已确认（持久化）或本次运行里关掉过；对 handledThisRun 的读取让界面能随之更新 */
export function isAutoLyricMatchHandled(trackId: string): boolean {
  return handledThisRun.has(trackId) || readConfirmed().includes(trackId)
}

/** 关掉提示：本次运行内不再询问，下次启动还会再问 */
export function dismissAutoLyricMatch(trackId: string) {
  handledThisRun.add(trackId)
}

/** 用户确认对应后不再询问；只留最近的若干条，免得无限增长 */
export function confirmAutoLyricMatch(trackId: string) {
  handledThisRun.add(trackId)
  const next = [...readConfirmed().filter(id => id !== trackId), trackId].slice(-MAX_CONFIRMED)
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next))
  } catch {
    // 存储不可用时本次运行内仍靠 handledThisRun 隐藏提示
  }
}
