// 供其他软件读取当前歌词的本地接口。服务由后端按设置启停，令牌只在复制时取，不留在页面里
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

export interface LyricsApiStatus {
  /** 正在监听的端口；没在运行时为 null */
  port: number | null
  error: 'port_in_use' | 'start_failed' | 'token_unavailable' | null
}

export interface PublishedLyrics {
  trackId: string
  state: 'ready' | 'loading' | 'unavailable'
  source: string
  sourceName: string
  spl: string
  /** 正值表示延后显示，与应用内的偏移方向相反 */
  trackOffsetMs: number
  sourceOffsetMs: number
}

export function publishLyrics(lyrics: PublishedLyrics): Promise<void> {
  return invoke('publish_local_lyrics', { lyrics })
}

export function getLyricsApiStatus(): Promise<LyricsApiStatus> {
  return invoke<LyricsApiStatus>('get_local_lyrics_api_status')
}

export function getLyricsApiToken(): Promise<string> {
  return invoke<string>('get_local_lyrics_api_token')
}

/** 换一个新令牌，还在用旧令牌的软件会立即断开 */
export function resetLyricsApiToken(): Promise<void> {
  return invoke('reset_local_lyrics_api_token')
}

export function onLyricsApiStatus(handler: (status: LyricsApiStatus) => void): Promise<UnlistenFn> {
  return listen<LyricsApiStatus>('local-lyrics-api:status', event => handler(event.payload))
}
