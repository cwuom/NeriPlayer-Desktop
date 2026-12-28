export interface BiliVideoSkipTarget {
  bvid: string
  cid: number
}

export interface BiliVideoSkipInterval {
  startMs: number
  endMs: number
}

export interface BiliVideoSkipRule extends BiliVideoSkipTarget {
  intervals: BiliVideoSkipInterval[]
  modifiedAt: number
  isDeleted: boolean
}

export const MAX_BILI_VIDEO_SKIP_INTERVALS = 100
export const MAX_BILI_VIDEO_SKIP_RULES = 2000
const MAX_BILI_SKIP_TIME_SECONDS = 86400
const BILI_SKIP_REWIND_TOLERANCE_MS = 1000

type SkipTrack = {
  id?: string
  source?: string
  album?: string
  syncPayload?: Record<string, unknown> | null
} | null | undefined

function payloadText(track: SkipTrack, ...keys: string[]): string | null {
  for (const key of keys) {
    const value = track?.syncPayload?.[key]
    if (typeof value === 'string' && value.trim()) return value.trim()
    if (typeof value === 'number' && Number.isFinite(value)) return String(value)
  }
  return null
}

export function isBiliVideoSkipTrack(track: SkipTrack): boolean {
  if (!track) return false
  return track.id?.toLowerCase().startsWith('bilibili:') === true
    || track.source?.toLowerCase() === 'bilibili'
    || payloadText(track, 'channelId', 'channel_id')?.toLowerCase() === 'bilibili'
    || /^Bilibili(?:\||$)/i.test(track.album ?? '')
    || /^Bilibili(?:\||$)/i.test(payloadText(track, 'album') ?? '')
}

function positiveInteger(value: unknown): number | null {
  const number = typeof value === 'number' ? value
    : typeof value === 'string' && /^\+?\d+$/.test(value.trim()) ? Number(value.trim()) : Number.NaN
  return Number.isSafeInteger(number) && number > 0 ? number : null
}

export function normalizeBiliVideoSkipTarget(target: BiliVideoSkipTarget | null | undefined): BiliVideoSkipTarget | null {
  const bvid = typeof target?.bvid === 'string' ? target.bvid.trim() : ''
  const cid = positiveInteger(target?.cid)
  return bvid && cid ? { bvid, cid } : null
}

export function biliVideoSkipTargetKey(target: BiliVideoSkipTarget): string {
  return `${target.bvid}|${target.cid}`
}

export function resolveBiliVideoSkipBvid(track: SkipTrack): string | null {
  if (!isBiliVideoSkipTrack(track)) return null
  const storedAlbum = payloadText(track, 'album')
  for (const album of [storedAlbum, track?.album]) {
    if (!/^Bilibili\|/i.test(album ?? '')) continue
    const bvid = album?.split('|')[2]?.trim()
    if (bvid) return bvid
  }
  const storedBvid = payloadText(track, 'bvid')
  if (storedBvid) return storedBvid
  const audioId = payloadText(track, 'audioId', 'audio_id')
  if (audioId && /^BV[0-9a-z]+$/i.test(audioId)) return audioId
  const id = track?.id?.replace(/^bilibili:/i, '').split(':')[0]?.trim()
  return id && /^BV[0-9a-z]+$/i.test(id) ? id : null
}

export function resolveBiliVideoSkipCid(track: SkipTrack): number | null {
  if (!isBiliVideoSkipTrack(track)) return null
  const storedCid = positiveInteger(payloadText(track, 'subAudioId', 'sub_audio_id'))
  if (storedCid) return storedCid
  for (const album of [payloadText(track, 'album'), track?.album]) {
    if (!/^Bilibili\|/i.test(album ?? '')) continue
    const cid = positiveInteger(album?.split('|')[1])
    if (cid) return cid
  }
  return null
}

export function resolveBiliVideoSkipTarget(track: SkipTrack): BiliVideoSkipTarget | null {
  const bvid = resolveBiliVideoSkipBvid(track), cid = resolveBiliVideoSkipCid(track)
  return bvid && cid ? { bvid, cid } : null
}

export function parseBiliSkipTime(value: string): number | null {
  const parts = value.trim().split(':')
  if (parts.length < 1 || parts.length > 3) return null
  if (parts.some(part => !/^[+-]?\d+$/.test(part.trim()))) return null
  const numbers = parts.map(part => Number(part.trim()))
  if (numbers.some(number => !Number.isSafeInteger(number) || number < 0)) return null
  if (numbers.length > 1 && numbers[numbers.length - 1]! > 59) return null
  if (numbers.length === 3 && numbers[1]! > 59) return null
  const seconds = numbers.reduce((total, part) => total * 60 + part, 0)
  return seconds <= MAX_BILI_SKIP_TIME_SECONDS ? seconds * 1000 : null
}

export function formatBiliSkipTime(positionMs: number): string {
  const totalSeconds = Number.isFinite(positionMs) ? Math.floor(Math.max(0, positionMs) / 1000) : 0
  const hours = Math.floor(totalSeconds / 3600)
  const minutes = Math.floor((totalSeconds % 3600) / 60)
  const seconds = totalSeconds % 60
  const padded = (number: number) => String(number).padStart(2, '0')
  return hours > 0 ? `${padded(hours)}:${padded(minutes)}:${padded(seconds)}` : `${padded(minutes)}:${padded(seconds)}`
}

export function normalizeBiliSkipIntervals(
  intervals: readonly BiliVideoSkipInterval[],
  durationMs = 0,
): BiliVideoSkipInterval[] {
  const maxEndMs = Number.isFinite(durationMs) && durationMs > 0 ? Math.round(durationMs) : Number.MAX_SAFE_INTEGER
  const sorted = intervals
    .filter(interval => interval && Number.isFinite(interval.startMs) && Number.isFinite(interval.endMs))
    .map(interval => ({ startMs: Math.max(0, Math.round(interval.startMs)), endMs: Math.min(maxEndMs, Math.round(interval.endMs)) }))
    .filter(interval => interval.endMs > interval.startMs)
    .sort((a, b) => a.startMs - b.startMs || a.endMs - b.endMs)
    .slice(0, MAX_BILI_VIDEO_SKIP_INTERVALS)
  const normalized: BiliVideoSkipInterval[] = []
  for (const interval of sorted) {
    const previous = normalized[normalized.length - 1]
    if (previous && interval.startMs <= previous.endMs) previous.endMs = Math.max(previous.endMs, interval.endMs)
    else normalized.push(interval)
  }
  return normalized
}

export function normalizeBiliVideoSkipRules(rules: unknown): BiliVideoSkipRule[] {
  if (!Array.isArray(rules)) return []
  const byTarget = new Map<string, BiliVideoSkipRule>()
  for (const raw of rules as BiliVideoSkipRule[]) {
    const target = normalizeBiliVideoSkipTarget(raw)
    if (!target) continue
    const rule: BiliVideoSkipRule = {
      ...target,
      intervals: raw.isDeleted === true ? [] : normalizeBiliSkipIntervals(Array.isArray(raw.intervals) ? raw.intervals : []),
      modifiedAt: Number.isFinite(raw.modifiedAt) ? Math.max(0, Math.round(raw.modifiedAt)) : 0,
      isDeleted: raw.isDeleted === true,
    }
    if (!rule.isDeleted && !rule.intervals.length) continue
    const key = biliVideoSkipTargetKey(target), previous = byTarget.get(key)
    if (!previous || rule.modifiedAt > previous.modifiedAt) byTarget.set(key, rule)
    else if (rule.modifiedAt === previous.modifiedAt) {
      if (previous.isDeleted && !rule.isDeleted) byTarget.set(key, rule)
      else if (!previous.isDeleted && !rule.isDeleted) {
        byTarget.set(key, { ...previous, intervals: normalizeBiliSkipIntervals([...previous.intervals, ...rule.intervals]) })
      }
    }
  }
  return [...byTarget.values()].sort((a, b) => (a.bvid < b.bvid ? -1 : a.bvid > b.bvid ? 1 : 0) || a.cid - b.cid).slice(0, MAX_BILI_VIDEO_SKIP_RULES)
}

export function intervalsForBiliVideoSkipPlayback(
  rules: readonly BiliVideoSkipRule[],
  target: BiliVideoSkipTarget | null,
  fallbackCid: number | null = null,
  fallbackBvid: string | null = null,
): BiliVideoSkipInterval[] {
  const normalizedTarget = normalizeBiliVideoSkipTarget(target)
  let matched: BiliVideoSkipRule | undefined
  if (normalizedTarget) {
    matched = rules.find(rule => rule.bvid === normalizedTarget.bvid && rule.cid === normalizedTarget.cid)
  } else {
    const candidates = fallbackCid !== null
      ? rules.filter(rule => fallbackCid > 0 && rule.cid === fallbackCid)
      : rules.filter(rule => !!fallbackBvid?.trim() && rule.bvid === fallbackBvid.trim())
    if (candidates.length === 1) matched = candidates[0]
  }
  return matched && !matched.isDeleted ? matched.intervals : []
}

/**
 * 这首 B 站视频播放中可能自动跳过：有自定义区间，或开着社区片段（片段异步加载，按开关保守判断）。
 * 两者都由前端的进度回调执行，生效期间轻量模式不能释放页面
 */
export function biliAutoSkipMayApply(
  track: SkipTrack,
  rules: readonly BiliVideoSkipRule[],
  target: BiliVideoSkipTarget | null,
  sponsorBlockEnabled: boolean,
): boolean {
  if (!isBiliVideoSkipTrack(track)) return false
  if (sponsorBlockEnabled) return true
  const cid = resolveBiliVideoSkipCid(track), bvid = resolveBiliVideoSkipBvid(track)
  // 只有 BV 号的整视频要等查出分 P 才知道用哪条规则：查询期间同一视频任一分 P 有区间都可能生效
  if (cid === null && bvid && !normalizeBiliVideoSkipTarget(target)) {
    return rules.some(rule => rule.bvid === bvid && !rule.isDeleted && rule.intervals.length > 0)
  }
  return intervalsForBiliVideoSkipPlayback(rules, target, cid, bvid).length > 0
}

export class BiliVideoSkipTracker {
  private skippedIntervals = new Set<string>()
  private lastPositionMs: number | null = null
  private lastIntervalsKey: string | null = null

  reset() {
    this.skippedIntervals.clear()
    this.lastPositionMs = null
    this.lastIntervalsKey = null
  }

  nextSkipPosition(intervals: readonly BiliVideoSkipInterval[], currentPositionMs: number, durationMs: number): number | null {
    const intervalsKey = JSON.stringify(intervals)
    if (this.lastIntervalsKey !== intervalsKey) {
      this.reset()
      this.lastIntervalsKey = intervalsKey
    }
    const positionMs = Math.max(0, currentPositionMs)
    if (this.lastPositionMs !== null && positionMs + BILI_SKIP_REWIND_TOLERANCE_MS < this.lastPositionMs) this.skippedIntervals.clear()
    this.lastPositionMs = positionMs
    let skipEndMs = positionMs, extendedRange: boolean
    const skippedInJump = new Set<string>()
    do {
      extendedRange = false
      for (const interval of intervals) {
        const key = `${interval.startMs}|${interval.endMs}`
        const endMs = durationMs > 0 ? Math.min(interval.endMs, durationMs) : interval.endMs
        if (this.skippedIntervals.has(key) || skippedInJump.has(key) || interval.startMs > skipEndMs || endMs <= positionMs || endMs <= interval.startMs) continue
        skippedInJump.add(key)
        if (endMs > skipEndMs) { skipEndMs = endMs; extendedRange = true }
      }
    } while (extendedRange)
    if (skipEndMs <= positionMs) return null
    for (const key of skippedInJump) this.skippedIntervals.add(key)
    return skipEndMs
  }
}

/** 取流或分 P 列表解析出的实际分 P；durationMs 是这一分 P 的时长，社区片段用它核对视频版本 */
export interface ResolvedBiliVideoTarget extends BiliVideoSkipTarget {
  durationMs?: number
}

/**
 * 从分 P 列表里挑出正在播放的分 P：存了 cid 按 cid 找；没存时与取流解析同一规则，按歌名对分 P 名、
 * 找不到才用首 P（对齐 Android selectBiliPlaybackPage）。缓存和下载绕过取流时也要选到缓存下来的那一 P，
 * 否则别的分 P 的区间和社区片段会套到这段音频上
 */
export function selectBiliVideoSkipOption<T extends ResolvedBiliVideoTarget & { label?: string }>(
  options: readonly T[],
  track: SkipTrack & { title?: string },
): T | undefined {
  const cid = resolveBiliVideoSkipCid(track)
  if (cid) return options.find(option => option.cid === cid)
  const songName = payloadText(track, 'name', 'originalName', 'original_name') ?? track?.title?.trim()
  return (songName ? options.find(option => option.label?.trim() === songName) : undefined) ?? options[0]
}

/** BilibiliSponsorBlock 社区片段，后端已按分 P、类别和时长筛好（对齐 Android BiliSponsorBlockSegment） */
export interface BiliSponsorBlockSegment {
  uuid: string
  category: string
  startMs: number
  endMs: number
}

/** durationMs 为 0 时不核对提交时长 */
export interface BiliSponsorBlockTarget extends BiliVideoSkipTarget {
  durationMs: number
}

const BILI_SPONSOR_BLOCK_REWIND_TOLERANCE_MS = 1000

/** 已在当前位置之前结束的片段不用跳；超出已知时长说明片段对应的是另一个视频版本 */
function sponsorSegmentOutOfRange(segment: BiliSponsorBlockSegment, positionMs: number, durationMs: number): boolean {
  return segment.endMs <= positionMs || (durationMs > 0 && segment.endMs > durationMs)
}

/**
 * 从当前位置起把相接或重叠的片段连成一次跳转；跳转终点延伸后，同一轮里先前因起点太晚略过的片段
 * 可能接得上，所以反复扫描到不再延伸为止
 */
function chainedSponsorSkip(
  segments: readonly BiliSponsorBlockSegment[],
  positionMs: number,
  durationMs: number,
  skippedSegmentIds: ReadonlySet<string>,
): { endMs: number, segmentIds: Set<string> } {
  let skipEndMs = positionMs, extendedRange: boolean
  const skippedInJump = new Set<string>()
  do {
    extendedRange = false
    for (const segment of segments) {
      if (skippedSegmentIds.has(segment.uuid) || skippedInJump.has(segment.uuid) || segment.startMs > skipEndMs
        || sponsorSegmentOutOfRange(segment, positionMs, durationMs)) continue
      skippedInJump.add(segment.uuid)
      if (segment.endMs > skipEndMs) { skipEndMs = segment.endMs; extendedRange = true }
    }
  } while (extendedRange)
  return { endMs: skipEndMs, segmentIds: skippedInJump }
}

/** 与自定义区间不同，片段按 UUID 记跳过状态，超出时长的片段不参与（对齐 Android BiliSponsorBlockSkipTracker） */
export class BiliSponsorBlockSkipTracker {
  private skippedSegmentIds = new Set<string>()
  private lastPositionMs: number | null = null

  reset() {
    this.skippedSegmentIds.clear()
    this.lastPositionMs = null
  }

  nextSkipPosition(segments: readonly BiliSponsorBlockSegment[], currentPositionMs: number, durationMs: number): number | null {
    const positionMs = Math.max(0, currentPositionMs)
    if (this.lastPositionMs !== null && positionMs + BILI_SPONSOR_BLOCK_REWIND_TOLERANCE_MS < this.lastPositionMs) {
      this.skippedSegmentIds.clear()
    }
    this.lastPositionMs = positionMs
    const skip = chainedSponsorSkip(segments, positionMs, durationMs, this.skippedSegmentIds)
    if (skip.endMs <= positionMs) return null
    for (const uuid of skip.segmentIds) this.skippedSegmentIds.add(uuid)
    return skip.endMs
  }
}

/** 时长优先用解析出的分 P 时长，取不到时退回曲目时长（对齐 Android） */
export function biliSponsorBlockTarget(target: ResolvedBiliVideoTarget, fallbackDurationMs = 0): BiliSponsorBlockTarget {
  const duration = (value: number | undefined) => Number.isFinite(value) && value! > 0 ? Math.round(value!) : 0
  return { bvid: target.bvid, cid: target.cid, durationMs: duration(target.durationMs) || duration(fallbackDurationMs) }
}

export function sameBiliSponsorBlockTarget(a: BiliSponsorBlockTarget | null, b: BiliSponsorBlockTarget | null): boolean {
  return a === b || (!!a && !!b && a.bvid === b.bvid && a.cid === b.cid && a.durationMs === b.durationMs)
}

interface SponsorBlockTrackState {
  trackId: string
  requestToken: number
  target: BiliSponsorBlockTarget | null
  segments: BiliSponsorBlockSegment[]
  loaded: boolean
  loading: boolean
  tracker: BiliSponsorBlockSkipTracker
}

/**
 * 当前播放请求的社区片段（对齐 Android BiliSponsorBlockPlaybackController）：曲目里存的分 P 先查，
 * 取流解析出的分 P 或时长不同就换成它重查；开关关闭时丢掉进行中的查询，重新打开再补查
 */
export class BiliSponsorBlockSession {
  private enabled = false
  private active: SponsorBlockTrackState | null = null
  private loadGeneration = 0

  constructor(
    private readonly isEnabled: () => boolean,
    private readonly loadSegments: (target: BiliSponsorBlockTarget) => Promise<BiliSponsorBlockSegment[]>,
    private readonly onLoadError: (error: unknown) => void = () => {},
  ) {}

  /** 新的播放请求；同一请求重复调用时只在存的分 P 变了才重查 */
  prepare(trackId: string, requestToken: number, target: BiliSponsorBlockTarget | null) {
    const current = this.active
    if (current?.trackId === trackId && current.requestToken === requestToken) {
      if (target && !sameBiliSponsorBlockTarget(current.target, target)) this.retarget(current, target)
    } else {
      this.replace(trackId, requestToken, target)
    }
    this.syncEnabled()
    this.maybeLoad()
  }

  /** 片段只认 view 解析出的分 P，不认曲目里可能已失效的 id */
  resolve(trackId: string, requestToken: number, target: BiliSponsorBlockTarget) {
    const current = this.active
    if (!(current?.trackId === trackId && current.requestToken === requestToken && sameBiliSponsorBlockTarget(current.target, target))) {
      this.replace(trackId, requestToken, target)
    }
    this.syncEnabled()
    this.maybeLoad()
  }

  nextSkipPosition(trackId: string, positionMs: number, durationMs: number): number | null {
    this.syncEnabled()
    const active = this.active
    if (!this.enabled || active?.trackId !== trackId) return null
    return active.tracker.nextSkipPosition(active.segments, positionMs, durationMs > 0 ? durationMs : active.target?.durationMs ?? 0)
  }

  private replace(trackId: string, requestToken: number, target: BiliSponsorBlockTarget | null) {
    this.loadGeneration++
    this.active = {
      trackId, requestToken, target, segments: [], loaded: false, loading: false, tracker: new BiliSponsorBlockSkipTracker(),
    }
  }

  private retarget(state: SponsorBlockTrackState, target: BiliSponsorBlockTarget) {
    this.loadGeneration++
    Object.assign(state, { target, segments: [], loaded: false, loading: false })
    state.tracker.reset()
  }

  private syncEnabled() {
    const enabled = this.isEnabled()
    if (enabled === this.enabled) return
    this.enabled = enabled
    if (enabled) {
      this.maybeLoad()
      return
    }
    this.loadGeneration++
    if (this.active) {
      this.active.loading = false
      this.active.tracker.reset()
    }
  }

  private maybeLoad() {
    const state = this.active, target = state?.target
    if (!this.enabled || !state || !target || state.loaded || state.loading) return
    const generation = this.loadGeneration
    state.loading = true
    const settle = (segments: BiliSponsorBlockSegment[]) => {
      if (generation !== this.loadGeneration || this.active !== state) return
      Object.assign(state, { segments, loaded: true, loading: false })
    }
    this.loadSegments(target).then(settle, error => {
      if (generation === this.loadGeneration) this.onLoadError(error)
      settle([])
    })
  }
}
