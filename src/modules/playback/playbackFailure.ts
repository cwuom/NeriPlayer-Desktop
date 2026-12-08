import type { PlaybackResolution } from './playbackSource'

/** 取流失败的原因（对齐 Android 播放失败提示的几类文案） */
export type PlaybackFailureReason =
  | 'no_permission'
  | 'no_play_url'
  | 'video_info_unavailable'
  | 'url_error'
  | 'requires_login'
  | 'po_token_unavailable'

/** 解析层抛出的带原因错误，播放层据此选择本地化提示 */
export class PlaybackFailure extends Error {
  constructor(readonly reason: PlaybackFailureReason, message: string) {
    super(message)
    this.name = 'PlaybackFailure'
  }
}

/** 后端只回固定短码（对齐 Android YouTubePoTokenUnavailableReason），不含令牌、URL 或 Cookie */
const PO_TOKEN_UNAVAILABLE_KEYS = {
  empty: 'player.playback_youtube_po_token_unavailable_empty',
  timeout: 'player.playback_youtube_po_token_unavailable_timeout',
} as const

export type PoTokenUnavailableCode = keyof typeof PO_TOKEN_UNAVAILABLE_KEYS

const FAILURE_MESSAGE_KEYS: Record<PlaybackFailureReason, string> = {
  no_permission: 'player.playback_no_permission',
  no_play_url: 'player.playback_no_play_url',
  video_info_unavailable: 'player.playback_video_info_unavailable',
  url_error: 'player.playback_url_error',
  requires_login: 'player.playback_login_required',
  // 实际按错误信息里的短码挑文案，见 playbackFailureMessageKey
  po_token_unavailable: PO_TOKEN_UNAVAILABLE_KEYS.timeout,
}

/** YouTube 取流只差 GVS PO token 时的短码：empty 是铸不出来，timeout 是没等到 */
export function poTokenUnavailableCode(message: string): PoTokenUnavailableCode | null {
  const code = /\bYouTube GVS PO token unavailable: (empty|timeout)\b/.exec(message)?.[1]
  return code === 'empty' || code === 'timeout' ? code : null
}

export function playbackFailureMessageKey(reason: PlaybackFailureReason, message = ''): string {
  if (reason === 'po_token_unavailable') {
    return PO_TOKEN_UNAVAILABLE_KEYS[poTokenUnavailableCode(message) ?? 'timeout']
  }
  return FAILURE_MESSAGE_KEYS[reason]
}

export const PLAYBACK_FAILURE_REASONS = Object.keys(FAILURE_MESSAGE_KEYS) as PlaybackFailureReason[]

export const BILI_VIDEO_INFO_UNAVAILABLE = 'Bilibili video info unavailable'

/** 远端明确拒绝了这条直链（403）：起播首包或曲中拉流都会带上状态码。只认 HTTP 状态的写法，字节数之类的数字不算 */
export function isForbiddenStreamError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error ?? '')
  return /\bHTTP\s+403\b|\bforbidden\b/i.test(message)
}

/** 流式起播撞上 403、退回整文件播放又因别的原因失败时，仍交出 403，候选循环才会把被拒的直链交回解析端 */
export function keepForbiddenStreamError(streamError: unknown, fallbackError: unknown): unknown {
  return isForbiddenStreamError(streamError) && !isForbiddenStreamError(fallbackError) ? streamError : fallbackError
}

// 对齐 Android SongUrlResolutionRetry：失败后最多再试 5 次，间隔 250ms × 次数
export const SONG_URL_RETRY_COUNT = 5
export const SONG_URL_RETRY_DELAY_MS = 250

/** 只重试可能是瞬时的失败；被新请求取代、身份不符、受限资源重试也不会成功 */
export function isRetryablePlaybackFailure(result: PlaybackResolution): boolean {
  return result.type === 'failure'
    && result.retryable
    && !/superseded|identity mismatch/i.test(result.message)
}

export interface SongUrlRetryOptions {
  retryCount?: number
  retryDelayMs?: number
  delay?: (ms: number) => Promise<void>
  /** 请求已作废（缓存清空、被强制刷新取代）时停止重试 */
  shouldContinue?: () => boolean
}

const wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms))

export async function retrySongUrlResolution(
  attempt: () => Promise<PlaybackResolution>,
  options: SongUrlRetryOptions = {},
): Promise<PlaybackResolution> {
  const retryCount = options.retryCount ?? SONG_URL_RETRY_COUNT
  const retryDelayMs = options.retryDelayMs ?? SONG_URL_RETRY_DELAY_MS
  const delay = options.delay ?? wait
  const shouldContinue = options.shouldContinue ?? (() => true)
  for (let attemptIndex = 0; ; attemptIndex++) {
    const result = await attempt()
    if (attemptIndex >= retryCount || !isRetryablePlaybackFailure(result) || !shouldContinue()) return result
    await delay(retryDelayMs * (attemptIndex + 1))
    if (!shouldContinue()) return result
  }
}

/** 同一曲目在冷却期内再次需要刷新地址时不再重试（对齐 Android URL_REFRESH_COOLDOWN_MS） */
export const PLAYBACK_REFRESH_COOLDOWN_MS = 10_000

export function shouldThrottlePlaybackRefresh(
  last: { key: string; at: number } | null,
  key: string,
  now: number,
  cooldownMs = PLAYBACK_REFRESH_COOLDOWN_MS,
): boolean {
  return !!last && last.key === key && now - last.at < cooldownMs
}
