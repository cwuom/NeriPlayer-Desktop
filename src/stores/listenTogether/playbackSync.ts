import type { ListenTogetherRoomState } from './protocol'

export const SOFT_SYNC_RECHECK_INTERVAL_MS = 500

const PLAYING_DRIFT_FORCE_MS = 2500
const HEARTBEAT_DRIFT_FORCE_MS = 5000
const PAUSED_DRIFT_FORCE_MS = 800
const TRACK_SWITCH_FORCE_MS = 500
const SOFT_SYNC_MIN_MS = 600
const SOFT_SYNC_FAST_MS = 1500
const ZERO_POSITION_ROLLBACK_GUARD_MS = 2000
const MAX_CLOCK_SAMPLE_RTT_MS = 30_000

const PASSIVE_POSITION_UPDATE_TYPES = new Set([
  'HEARTBEAT',
  'WATCHDOG',
  'WATCHDOG_STALL',
  'LINK_READY',
  'LINK_UNAVAILABLE',
  'MEMBER_JOINED',
  'MEMBER_LEFT',
])

function nonnegativePosition(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.trunc(value)) : 0
}

export function resolveExpectedPosition(
  state: ListenTogetherRoomState,
  serverNowMs: number,
  overridePositionMs?: number,
): number {
  const playback = state.playback
  const durationMs = state.track?.durationMs ?? state.queue[state.currentIndex]?.durationMs ?? 0
  let position = overridePositionMs
  if (position === undefined) {
    position = playback.basePositionMs
    if (playback.state === 'playing' && playback.baseTimestampMs > 0) {
      position += (serverNowMs - playback.baseTimestampMs) * playback.playbackRate
    }
  }
  position = nonnegativePosition(position)
  if (playback.repeatMode === 1 && durationMs > 0) {
    position %= durationMs
  }
  return durationMs > 0 ? Math.min(position, durationMs) : position
}

export interface PositionSyncInput {
  expectedPositionMs: number
  localPositionMs: number
  desiredPlaying: boolean
  isController: boolean
  causeType?: string | null
  playbackContextChanged?: boolean
  targetIndexChanged?: boolean
  trackSwitchGracePeriodActive?: boolean
  forcePositionSync?: boolean
}

export interface PositionSyncResult {
  seekTo?: number
  rate: number | null
}

export function resolvePositionSync(input: PositionSyncInput): PositionSyncResult {
  const localPosition = nonnegativePosition(input.localPositionMs)
  let expectedPosition = nonnegativePosition(input.expectedPositionMs)
  const reload = !!input.playbackContextChanged || !!input.targetIndexChanged
  const passive = PASSIVE_POSITION_UPDATE_TYPES.has(input.causeType ?? '')
  const deferTrackSwitch = !!input.trackSwitchGracePeriodActive && passive
  const ignoreZeroRollback = passive && input.desiredPlaying && expectedPosition === 0
    && localPosition >= ZERO_POSITION_ROLLBACK_GUARD_MS && !reload
  if (deferTrackSwitch || ignoreZeroRollback) expectedPosition = localPosition

  const signedDrift = expectedPosition - localPosition
  const drift = Math.abs(signedDrift)
  const forceThreshold = !input.desiredPlaying
    ? PAUSED_DRIFT_FORCE_MS
    : input.causeType === 'HEARTBEAT'
      ? HEARTBEAT_DRIFT_FORCE_MS
      : PLAYING_DRIFT_FORCE_MS
  const shouldSeek = !!input.forcePositionSync
    || input.causeType === 'LISTENER_SAFETY_RESUME'
    || (!deferTrackSwitch && (reload
      ? expectedPosition > 0 || drift > TRACK_SWITCH_FORCE_MS
      : drift > forceThreshold))
  if (shouldSeek) return { seekTo: expectedPosition, rate: null }
  if (!input.desiredPlaying || input.isController
    || drift < SOFT_SYNC_MIN_MS || drift >= PLAYING_DRIFT_FORCE_MS) {
    return { rate: null }
  }
  const rate = signedDrift >= SOFT_SYNC_FAST_MS
    ? 1.05
    : signedDrift > 0
      ? 1.03
      : signedDrift <= -SOFT_SYNC_FAST_MS
        ? 0.95
        : 0.97
  return { rate }
}

export interface SoftSyncRecheckInput {
  currentRate: number
  sessionConnected: boolean
  isController: boolean
  desiredPlaying: boolean
  localPlaying: boolean
  currentTrackMatchesRoom: boolean
  expectedPositionMs: number
  localPositionMs: number
}

export function resolveSoftSyncRecheckAction(
  input: SoftSyncRecheckInput,
): 'none' | 'reset_rate' | 'keep_rate' | 'apply_state' {
  if (Math.abs(input.currentRate - 1) < 0.001) return 'none'
  if (!input.sessionConnected || input.isController || !input.desiredPlaying
    || !input.localPlaying || !input.currentTrackMatchesRoom) return 'reset_rate'
  const drift = Math.abs(nonnegativePosition(input.expectedPositionMs)
    - nonnegativePosition(input.localPositionMs))
  if (drift >= PLAYING_DRIFT_FORCE_MS) return 'apply_state'
  return drift < SOFT_SYNC_MIN_MS ? 'reset_rate' : 'keep_rate'
}

export function acceptRoomState(
  current: ListenTogetherRoomState | null,
  candidate: ListenTogetherRoomState,
  activeRoomId: string | null,
  lastAppliedVersion = -1,
): ListenTogetherRoomState | null {
  if (candidate.roomId !== activeRoomId || !Number.isFinite(candidate.version)) return null
  const latestVersion = Math.max(lastAppliedVersion,
    current?.roomId === activeRoomId ? current.version : -1)
  if (candidate.version < latestVersion) return null
  if (current?.roomId === activeRoomId && candidate.version === latestVersion) return current
  return candidate
}

/** 服务器时间 = performance.now() + offsetMs。按单调时钟记，系统校时不会让期望位置跳一下 */
export interface ServerClock {
  offsetMs: number
  /** 至少有一个往返样本；单向样本含网络延迟，只在这之前用 */
  roundTrip: boolean
  /** 本机时钟变过，下一个样本直接取代它，不再平滑 */
  stale?: boolean
}

export interface ServerClockSample {
  serverNowMs?: number | null
  /** 往返样本才有：请求发出时的 performance.now() */
  sentAtElapsedMs?: number
  nowElapsedMs: number
}

/** 这个样本测出的偏移；往返样本按往返时间的中点算，服务器没给时间或往返离谱时是 null */
function sampledOffset({ serverNowMs, sentAtElapsedMs, nowElapsedMs }: ServerClockSample): number | null {
  if (serverNowMs == null || !Number.isFinite(serverNowMs) || serverNowMs <= 0) return null
  const rtt = sentAtElapsedMs === undefined ? 0 : nowElapsedMs - sentAtElapsedMs
  if (rtt < 0 || rtt > MAX_CLOCK_SAMPLE_RTT_MS) return null
  return serverNowMs - nowElapsedMs + rtt / 2
}

export function updateServerClock(previous: ServerClock | null, sample: ServerClockSample): ServerClock | null {
  const offsetMs = sampledOffset(sample)
  if (offsetMs === null) return previous
  const roundTrip = sample.sentAtElapsedMs !== undefined
  const current = previous?.stale ? null : previous
  if (!roundTrip && current?.roundTrip) return current
  // 第一个往返样本直接取代之前单向样本的估计
  if (!current || current.roundTrip !== roundTrip) return { offsetMs, roundTrip }
  return { offsetMs: (current.offsetMs * 7 + offsetMs * 3) / 10, roundTrip }
}

export interface TrackOccurrence {
  stableKey: string
  occurrence: number
}

export function trackOccurrenceAt(
  queue: readonly { stableKey: string }[],
  index: number,
): TrackOccurrence | null {
  if (!Number.isInteger(index) || index < 0 || index >= queue.length) return null
  const stableKey = queue[index]!.stableKey
  let occurrence = 0
  for (let i = 0; i < index; i++) {
    if (queue[i]!.stableKey === stableKey) occurrence++
  }
  return { stableKey, occurrence }
}

export function findTrackOccurrenceIndex(
  queue: readonly { stableKey: string }[],
  reference: TrackOccurrence | null,
): number {
  if (!reference || !Number.isInteger(reference.occurrence) || reference.occurrence < 0) return -1
  let occurrence = 0
  return queue.findIndex(track => {
    if (track.stableKey !== reference.stableKey) return false
    return occurrence++ === reference.occurrence
  })
}
