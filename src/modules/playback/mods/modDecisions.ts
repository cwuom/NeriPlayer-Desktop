// 只有试听、放不了的时候，模组可以决定接下来怎么办。没有模组过问时一切照旧
import type { TrackInfo } from '@/types/track'
import type { ModAction } from '@/modules/mods/source/answers'
import { modAudio, type ModAudioPort, type ModFailureKind } from './modAudio'
import { PlaybackFailure, type PlaybackFailureDetails, type PlaybackLimit } from '../playbackFailure'
import type { PlaybackSourceSettings, ResolvedPlaybackSource } from '../playbackSource'

/** 模组随地址说的话 */
export interface PlaybackNotice { text: string | null, action: ModAction | null }

/** 模组要求再试时，一首歌最多再试这么多次 */
const MAX_RETRIES = 3
const PLAIN_PREVIEW: PlaybackLimit = { kind: 'preview', reason: null, message: null, preview: null }

export const chooseTrackQuality = (track: TrackInfo, settings: PlaybackSourceSettings): Promise<void> =>
  modAudio()?.chooseQuality(track, settings) ?? Promise.resolve()

export const isDecided = (error: unknown): boolean => error instanceof PlaybackFailure && !!error.details.decision

/** 只有一段试听时问要不要放。不放就当作这首歌放不了 */
export async function askAboutPreview(track: TrackInfo, { limit, notice }: ResolvedPlaybackSource): Promise<void> {
  const answer = await modAudio()?.limited(track, limit ?? PLAIN_PREVIEW)
  if (!answer || answer === 'play') return
  throw new PlaybackFailure('mod_preview', notice?.text ?? '', 'definitive', {
    action: notice?.action, decision: answer, quiet: answer === 'skip',
  })
}

function kindOf(error: unknown): ModFailureKind {
  if (!(error instanceof PlaybackFailure)) return 'playback'
  return error.reason === 'requires_login' || error.reason === 'mod_sign_in' ? 'login' : 'unavailable'
}

function decided(error: unknown, details: PlaybackFailureDetails): PlaybackFailure {
  if (error instanceof PlaybackFailure) {
    return new PlaybackFailure(error.reason, error.message, error.kind, { ...error.details, ...details })
  }
  return new PlaybackFailure('stream_error', error instanceof Error ? error.message : String(error), undefined, details)
}

async function askAboutLimit(port: ModAudioPort, track: TrackInfo, error: unknown): Promise<PlaybackFailure | null> {
  const limit = error instanceof PlaybackFailure ? error.details.limit : undefined
  const answer = limit ? await port.limited(track, limit) : null
  return answer === 'skip' || answer === 'stop' ? decided(error, { decision: answer, quiet: answer === 'skip' }) : null
}

/** 来源不让放时先问这个，没有回答再问放不了怎么办 */
async function decide(track: TrackInfo, error: unknown, attempt: number): Promise<PlaybackFailure | 'retry' | null> {
  const port = modAudio()
  if (!port || isDecided(error)) return null
  const limited = attempt === 1 ? await askAboutLimit(port, track, error) : null
  if (limited) return limited
  const answer = await port.recover(track, kindOf(error), attempt)
  if (answer === 'retry') return attempt <= MAX_RETRIES ? 'retry' : null
  return answer && decided(error, { decision: answer })
}

/** 装载一首歌，放不了时按模组说的再试、换一首或者停下 */
export async function recoverWithMods<T>(
  track: TrackInfo, isCurrent: () => boolean, load: (again: boolean) => Promise<T>,
): Promise<T | null> {
  for (let attempt = 1; ; attempt += 1) {
    try {
      return await load(attempt > 1)
    } catch (error) {
      if (!isCurrent()) return null
      const decision = await decide(track, error, attempt)
      if (!isCurrent()) return null
      if (decision !== 'retry') throw decision ?? error
    }
  }
}
