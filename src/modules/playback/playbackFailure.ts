import { serverErrorMessageKey, serverRetryAfterMs } from '@/modules/server/errors'
import type { ModAction, ModPreview } from '@/modules/mods/source/answers'
import type { PlaybackResolution } from './playbackSource'

/** 取流失败的原因（对齐 Android 播放失败提示的几类文案） */
export type PlaybackFailureReason =
  | 'no_permission'
  | 'no_play_url'
  | 'video_info_unavailable'
  | 'url_error'
  | 'requires_login'
  | 'po_token_unavailable'
  | 'server_error'
  | 'mod_refused'
  | 'mod_sign_in'
  | 'mod_unavailable'
  | 'mod_network'
  | 'mod_playlist'
  | 'mod_failed'
  | 'mod_preview'
  | 'stream_error'

/** 来源说的限制：只有一段试听，或者不让放。`reason` 是来源自己的一个词，`message` 给用户看 */
export interface PlaybackLimit {
  kind: 'preview' | 'refused'
  reason: string | null
  message: string | null
  preview: ModPreview | null
}

export interface PlaybackFailureDetails {
  limit?: PlaybackLimit
  /** 模组写在提示旁边的按钮 */
  action?: ModAction | null
  /** 模组说接下来换一首还是停下，没有过问时照应用自己的规则 */
  decision?: 'skip' | 'stop'
  /** 模组让跳过的，不用再告诉用户 */
  quiet?: boolean
}

/**
 * 一轮解析失败的类别，决定之后还值不值得重试（对齐 Android SongUrlFailureKind）：
 * transient 异常或无法识别的应答；unconfirmed 服务端答了却没给地址；definitive 明确无版权或已下架
 */
export type PlaybackFailureKind = 'transient' | 'unconfirmed' | 'definitive'

/** 解析层抛出的带原因错误，播放层据此选择本地化提示 */
export class PlaybackFailure extends Error {
  constructor(
    readonly reason: PlaybackFailureReason,
    message: string,
    readonly kind?: PlaybackFailureKind,
    readonly details: PlaybackFailureDetails = {},
  ) {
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
  // 同上，按后端给出的失败类别挑文案
  server_error: 'server.error_unknown',
  mod_refused: 'mods.play_refused',
  mod_sign_in: 'mods.play_sign_in',
  mod_unavailable: 'mods.song_unavailable',
  mod_network: 'player.playback_network_error',
  mod_playlist: 'mods.play_playlist_unsupported',
  mod_failed: 'mods.song_failed',
  mod_preview: 'player.playback_preview_only',
  // 有地址但是放不出来，原因照原样显示
  stream_error: 'player.play_failed',
}

/** 这几种是模组写给用户看的 */
const TOLD_BY_MOD: readonly PlaybackFailureReason[] = ['mod_refused', 'mod_sign_in', 'mod_preview']

/** 模组写的说明原样显示，没有写时用应用自己的说法。不是模组的失败时是 null */
export function modFailureText(
  reason: PlaybackFailureReason, message: string, translate: (key: string, params?: unknown[]) => string,
): string | null {
  if (!reason.startsWith('mod_')) return null
  if (message && TOLD_BY_MOD.includes(reason)) return message
  return translate(FAILURE_MESSAGE_KEYS[reason], [message])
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
  if (reason === 'server_error') return serverErrorMessageKey(message)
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
/** 开始解析这么久以后不再另起一轮：每轮都等到网络超时的话，5 次重试会让人干等好几分钟 */
export const SONG_URL_RETRY_BUDGET_MS = 60_000

const FAILURE_KIND_MAX_RETRIES: Record<PlaybackFailureKind, number> = {
  transient: SONG_URL_RETRY_COUNT,
  // 可能是风控之类的瞬时情况，只再试一次
  unconfirmed: 1,
  definitive: 0,
}

/** 所有 YouTube 客户端都答 ERROR：视频已删或不存在，文案由后端 playback/outcome.rs 给出 */
const YOUTUBE_VIDEO_UNAVAILABLE = 'YouTube video unavailable'

/** 只重试可能是瞬时的失败；被新请求取代、身份不符、受限资源重试也不会成功 */
export function isRetryablePlaybackFailure(result: PlaybackResolution): boolean {
  return result.type === 'failure'
    && result.retryable
    && !/superseded|identity mismatch/i.test(result.message)
    && !result.message.includes(YOUTUBE_VIDEO_UNAVAILABLE)
}

/** 这次结果之后最多还能重试几次；没标类别的失败按瞬时失败处理，其他平台保持原有的 5 次 */
export function playbackFailureRetryLimit(result: PlaybackResolution): number {
  if (!isRetryablePlaybackFailure(result) || result.type !== 'failure') return 0
  return FAILURE_KIND_MAX_RETRIES[result.failureKind ?? 'transient']
}

export interface SongUrlRetryOptions {
  retryCount?: number
  retryDelayMs?: number
  delay?: (ms: number) => Promise<void>
  now?: () => number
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
  const now = options.now ?? Date.now
  const retryUntil = now() + SONG_URL_RETRY_BUDGET_MS
  for (let attemptIndex = 0; ; attemptIndex++) {
    const result = await attempt()
    // 预算按最后一轮的失败类别收紧：先瞬时失败、再答复无地址时，不再按瞬时失败继续试
    if (attemptIndex >= Math.min(retryCount, playbackFailureRetryLimit(result)) || !shouldContinue()) return result
    // 服务器要求等的时间也算进预算；等不起就先报失败，提前再试只会继续被拒
    const requestedMs = result.type === 'failure' ? serverRetryAfterMs(result.message) : 0
    if (now() + requestedMs >= retryUntil) return result
    await delay(Math.max(retryDelayMs * (attemptIndex + 1), requestedMs))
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
