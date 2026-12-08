// 把本地歌曲同步到网易云歌单（对齐 Android NeteasePlaylistSync 与 NowPlayingNeteasePlaylistOwner）。
// 这里只按曲目来源解析出网易云歌曲 id；云端比对、分批写入和 524 校验都在后端完成
import { invoke } from '@tauri-apps/api/core'
import type { TrackInfo } from '@/types/track'
import { resolveCommentTarget } from '@/modules/playback/commentTarget'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import { getPlaybackSourceKind } from '@/modules/playback/playbackSource'

/** 与 neri-platform playlist_sync.rs 的 SYNC_LOGIN_REQUIRED 一致 */
export const NETEASE_SYNC_LOGIN_REQUIRED = 'NETEASE_SYNC_LOGIN_REQUIRED'

export type NeteaseSyncMessage =
  | 'empty_songs'
  | 'no_supported_songs'
  | 'login_required'
  | 'all_synced'
  | 'compare_failed'

export interface NeteaseSyncSong {
  neteaseId: number | null
  name: string
  artist: string
  durationMs: number
}

export interface NeteaseSyncPlan {
  totalSongs: number
  supportedSongs: number
  skippedUnsupported: number
  skippedExisting: number
  /** 云端还没有的歌在提交列表里的下标 */
  pending: number[]
  compareSucceeded: boolean
  message: NeteaseSyncMessage | null
}

export interface NeteaseSyncResult {
  totalSongs: number
  supportedSongs: number
  skippedUnsupported: number
  skippedExisting: number
  added: number
  failed: number
  message: NeteaseSyncMessage | null
  targetPlaylistId: number | null
  rejectedSongIds: number[]
  rejectionMessage: string | null
}

export interface NeteaseRemotePlaylist {
  id: number
  name: string
  trackCount: number
}

export type NeteaseCollectionOutcome = 'added' | 'existing' | 'failed'

/** 同步结果提示的样式：没有可同步的歌不是成功，也不是出错 */
export type NeteaseSyncTone = 'success' | 'info' | 'error'

/** 播放器当前装载的音频；audioInfo 只描述 trackKey 这一首 */
export interface LoadedNeteasePlayback {
  audioInfo: { source?: string } | null | undefined
  trackKey: string | null
  loading: boolean
}

type Translate = (key: string, params?: Record<string, unknown>) => string

const NETEASE_LYRIC_SOURCES = new Set(['CLOUD_MUSIC', 'NETEASE'])
const PROBLEM_MESSAGES = new Set<NeteaseSyncMessage>(['compare_failed', 'login_required'])
const NOTHING_SYNCED_MESSAGES = new Set<NeteaseSyncMessage>(['empty_songs', 'no_supported_songs'])
const NETEASE_COVER_HOST = 'music.126.net'
const NETEASE_ALBUM_PREFIX = 'Netease'

const MESSAGE_KEYS: Record<NeteaseSyncMessage, string> = {
  empty_songs: 'library.netease_sync_empty',
  no_supported_songs: 'library.netease_sync_no_supported',
  login_required: 'library.netease_sync_login_required',
  all_synced: 'library.netease_sync_all_synced',
  compare_failed: 'library.netease_sync_compare_failed',
}

function payloadText(track: TrackInfo, ...keys: string[]): string | undefined {
  for (const key of keys) {
    const value = track.syncPayload?.[key]
    if (typeof value === 'string' && value.trim()) return value.trim()
    if (typeof value === 'number' && Number.isFinite(value)) return String(value)
  }
  return undefined
}

function positiveId(value: string | undefined): number | null {
  if (!value || !/^\d+$/.test(value)) return null
  const id = Number(value)
  return Number.isSafeInteger(id) && id > 0 ? id : null
}

/** 曲目自身的数字 id：网易云曲目取 netease: 后缀，其余取同步载荷里 Android 的 id */
function songId(track: TrackInfo): number | null {
  const suffix = /^netease:/i.test(track.id) ? positiveId(track.id.slice('netease:'.length)) : null
  return suffix ?? positiveId(payloadText(track, 'id')) ?? positiveId(track.id)
}

function hasNeteaseSource(track: TrackInfo): boolean {
  const album = payloadText(track, 'album') ?? track.album
  return getPlaybackSourceKind(track) === 'netease' || !!album?.startsWith(NETEASE_ALBUM_PREFIX)
}

function hasNeteaseCover(track: TrackInfo): boolean {
  const covers = [payloadText(track, 'coverUrl', 'cover_url'), payloadText(track, 'originalCoverUrl', 'original_cover_url')]
  return covers.some(url => url?.toLowerCase().includes(NETEASE_COVER_HOST))
}

function channelAudioId(track: TrackInfo): number | null {
  if (payloadText(track, 'channelId', 'channel_id')?.toLowerCase() !== 'netease') return null
  return positiveId(payloadText(track, 'audioId', 'audio_id'))
}

function matchedLyricSongId(track: TrackInfo): number | null {
  const source = payloadText(track, 'matchedLyricSource', 'matched_lyric_source')?.toUpperCase()
  if (!source || !NETEASE_LYRIC_SOURCES.has(source)) return null
  // 桌面端「获取歌曲信息」存的是带平台前缀的 netease:42，Android 存纯数字；其他平台的前缀不认
  return positiveId(payloadText(track, 'matchedSongId', 'matched_song_id')?.replace(/^netease:/i, ''))
}

function ownSourceSongId(track: TrackInfo): number | null {
  const own = songId(track)
  if (own && hasNeteaseSource(track)) return own
  return matchedLyricSongId(track) ?? (own && hasNeteaseCover(track) ? own : null)
}

/**
 * 对齐 Android resolveNeteaseSongId：先认同步来源标明的网易云 audioId，再认网易云来源曲目自身的 id，
 * 然后是匹配过网易云歌词的 id，最后兼容旧数据里只留下网易云封面的曲目。
 * 桌面端本地曲目的 id 是文件路径，所以不像 Android 那样要求 id 是正数，只要求有 id
 */
export function resolveNeteaseSyncId(track: TrackInfo): number | null {
  return channelAudioId(track) ?? (track.id ? ownSourceSongId(track) : null)
}

/** 比对用原始名字，本地改过的名字不算（对齐 Android toNeteaseFingerprint） */
export function toNeteaseSyncSong(track: TrackInfo, neteaseId = resolveNeteaseSyncId(track)): NeteaseSyncSong {
  return {
    neteaseId,
    name: payloadText(track, 'originalName', 'original_name') ?? payloadText(track, 'customName', 'custom_name') ?? track.title,
    artist: payloadText(track, 'originalArtist', 'original_artist') ?? payloadText(track, 'customArtist', 'custom_artist') ?? track.artist,
    durationMs: Math.max(0, Math.round(track.durationMs || 0)),
  }
}

/** 能同步的曲目，保留重复行（对齐 filterNeteaseLikeSyncCandidatesPreservingDuplicates） */
export function neteaseSyncCandidates(tracks: readonly TrackInfo[]): TrackInfo[] {
  return tracks.filter(track => resolveNeteaseSyncId(track) !== null)
}

/** 下载文件播放时没有来源字段，仍是网易云歌曲本身；本地回退或换源时来源是 local / bilibili */
function playsNeteaseAudio(audioInfo: { source?: string } | null | undefined): boolean {
  return !!audioInfo && (audioInfo.source === undefined || audioInfo.source === 'netease')
}

/**
 * 正在播放的歌能否收藏到网易云歌单（对齐 Android canCollectToNeteasePlaylist）：
 * 必须是网易云歌曲，且当前不是本地回退或换源后的音频。
 * 删掉正在播放的歌或新歌还在加载时，选中的曲目还没装载自己的音频，不能借上一首的音频来源判断
 */
export function neteaseCollectionSong(
  track: TrackInfo | null | undefined,
  playback: LoadedNeteasePlayback,
): NeteaseSyncSong | null {
  if (!track || isNeteasePlaybackPending(track, playback) || !playsNeteaseAudio(playback.audioInfo)) return null
  const id = neteaseCollectionTargetId(track)
  return id ? toNeteaseSyncSong(track, id) : null
}

/** 选中曲目自己的音频还没装载好：加载中、断流重载，或选中项刚换成别的条目 */
export function isNeteasePlaybackPending(
  track: TrackInfo | null | undefined,
  playback: Pick<LoadedNeteasePlayback, 'trackKey' | 'loading'>,
): boolean {
  return !!track && (playback.loading || playback.trackKey !== loadedPlaybackTrackKey(track))
}

/** 选中曲目的网易云歌曲 id，不看装载的音频；提交的是正在播放的网易云 id，不回退到歌词匹配的 id */
export function neteaseCollectionTargetId(track: TrackInfo | null | undefined): number | null {
  const target = track ? resolveCommentTarget(track) : null
  return target?.platform === 'netease' ? positiveId(target.target) : null
}

export function fetchNeteaseSyncPlaylists(): Promise<NeteaseRemotePlaylist[]> {
  return invoke<NeteaseRemotePlaylist[]>('get_netease_sync_playlists')
}

/** targetPlaylistId 为 null 表示「我喜欢的音乐」 */
export function prepareNeteaseSyncPlan(tracks: readonly TrackInfo[], targetPlaylistId: number | null): Promise<NeteaseSyncPlan> {
  return invoke<NeteaseSyncPlan>('prepare_netease_sync_plan', {
    targetPlaylistId,
    songs: tracks.map(track => toNeteaseSyncSong(track)),
  })
}

export function syncSongsToNetease(songs: NeteaseSyncSong[], targetPlaylistId: number | null): Promise<NeteaseSyncResult> {
  return invoke<NeteaseSyncResult>('sync_to_netease_playlist', { targetPlaylistId, songs })
}

export function syncTracksToNetease(tracks: readonly TrackInfo[], targetPlaylistId: number | null): Promise<NeteaseSyncResult> {
  return syncSongsToNetease(tracks.map(track => toNeteaseSyncSong(track)), targetPlaylistId)
}

export function pendingSyncTracks(plan: NeteaseSyncPlan, tracks: readonly TrackInfo[]): TrackInfo[] {
  return plan.pending.flatMap(index => tracks[index] ?? [])
}

export function isNeteaseSyncLoginRequired(error: unknown): boolean {
  return String(error ?? '').includes(NETEASE_SYNC_LOGIN_REQUIRED)
}

export function neteaseSyncMessageText(message: NeteaseSyncMessage, t: Translate): string {
  return t(MESSAGE_KEYS[message])
}

function resultSummary(result: NeteaseSyncResult, t: Translate): string {
  if (result.message) return neteaseSyncMessageText(result.message, t)
  return result.totalSongs === 0
    ? t('library.netease_sync_empty')
    : t('library.netease_sync_result', {
      total: result.totalSongs,
      added: result.added,
      existing: result.skippedExisting,
      unsupported: result.skippedUnsupported,
      failed: result.failed,
    })
}

/** 同步结果提示：目标歌单、结果统计、网易云拒绝的原因、跳过的非网易云歌曲（对齐 handleNeteaseSyncResult） */
export function neteaseSyncResultText(
  result: NeteaseSyncResult,
  t: Translate,
  options: { unsupportedCount?: number; targetName?: string } = {},
): string {
  const parts: string[] = []
  if (options.targetName) parts.push(t('library.netease_sync_target', { name: options.targetName }))
  parts.push(resultSummary(result, t))
  if (result.rejectionMessage && result.rejectedSongIds.length > 0) {
    parts.push(t('library.netease_sync_rejected', { count: result.rejectedSongIds.length, reason: result.rejectionMessage }))
  }
  if (options.unsupportedCount) parts.push(t('library.netease_sync_unsupported', { count: options.unsupportedCount }))
  return parts.join(' ')
}

export function neteaseSyncResultTone(result: NeteaseSyncResult): NeteaseSyncTone {
  if (result.failed > 0 || (result.message !== null && PROBLEM_MESSAGES.has(result.message))) return 'error'
  return result.message !== null && NOTHING_SYNCED_MESSAGES.has(result.message) ? 'info' : 'success'
}

export function isNeteaseSyncProblem(message: NeteaseSyncMessage): boolean {
  return PROBLEM_MESSAGES.has(message)
}

/** 单曲收藏的结果（对齐 neteasePlaylistCollectionResultText） */
export function neteaseCollectionOutcome(result: NeteaseSyncResult): NeteaseCollectionOutcome {
  if (result.failed > 0 || result.skippedUnsupported > 0) return 'failed'
  if (result.added > 0) return 'added'
  return result.skippedExisting > 0 ? 'existing' : 'failed'
}
