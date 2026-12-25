// 播放器、收听历史和下载在各自的入口处问模组的那几句。没有模组订阅时马上放行。
// 这里不能引用播放器，它要引用这里
import i18n from '@/i18n'
import { reportToMod } from '@/modules/mods/api'
import { editedText, isRefusal } from '@/modules/mods/app/answers'
import { originalOf } from '@/modules/mods/app/labels'
import { firstHookAnswer, foldHook, hasHook } from '@/modules/mods/hooks'
import { fieldsOf } from '@/modules/mods/read'
import type { InstalledMod } from '@/modules/mods/types'
import { PlaybackFailure, type PlaybackLimit } from '@/modules/playback/playbackFailure'
import { useHistoryStore } from '@/stores/history'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { useToastStore, type ToastOptions } from '@/stores/toast'
import type { TrackInfo } from '@/types/track'
import type { ModAction } from '@/modules/mods/source/answers'
import { artistTextOf, shareSong } from '../songs'

/** 房间里大家听的要一样，由不得一台机器上的模组。`lan` 是局域网房间正在接管 */
export const followsRoom = (lan: unknown): boolean => !!lan || useListenTogetherStore().isInSession

/** 不同意的那个模组，都同意时是 null。每一次不同意都记在它的日志里 */
async function refusing(hook: string, track: TrackInfo): Promise<InstalledMod | null> {
  if (!hasHook(hook)) return null
  const mod = await firstHookAnswer(hook, { song: shareSong(track) }, (asked, answer) => (isRefusal(answer) ? asked : null))
  if (mod) reportToMod(mod.manifest.id, 'i', `${hook} refused: ${track.title}`).catch(() => {})
  return mod
}

/** 开始放一首歌以前。模组不让放时抛出，和放不出来的歌一样换下一首 */
export async function askBeforePlay(track: TrackInfo): Promise<void> {
  const mod = await refusing('player.beforePlay', track)
  if (mod) throw new PlaybackFailure('mod_refused', i18n.global.t('mods.refused_play', [mod.manifest.name, track.title]))
}

/** 记进收听历史。模组可以不让记，不用告诉用户 */
export function recordHistory(track: TrackInfo): void {
  if (!hasHook('history.record')) return useHistoryStore().record(originalOf(track))
  // 等模组回答的时候可能已经换了歌，记的是开始放的时间
  const playedAt = Date.now()
  void refusing('history.record', track).then(mod => { if (!mod) useHistoryStore().recordLate(originalOf(track), playedAt) })
}

/** 能不能下载。不能时已经告诉用户了 */
export async function mayDownload(track: TrackInfo): Promise<boolean> {
  const mod = await refusing('download.before', track)
  if (mod) useToastStore().show(i18n.global.t('mods.refused_download', [mod.manifest.name, track.title]), 'info')
  return !mod
}

/** 写进下载文件的歌名和歌手 */
export async function downloadTags<T extends TrackInfo>(track: T): Promise<T> {
  if (!hasHook('download.tags')) return track
  return foldHook('download.tags', track, (_, current, answer) => {
    const tags = fieldsOf(answer)
    const title = editedText(tags.title, current.title)
    const artist = editedText(artistTextOf(tags), current.artist)
    return title || artist ? { ...current, ...(title ? { title } : {}), ...(artist ? { artist } : {}) } : current
  }, current => ({ song: shareSong(current) }))
}

/** 播放器里一闪而过的事，状态里看不出来，由它自己说一声 */
export interface PlayerWatcher {
  /** `limit` 是来源说的不让放的原因 */
  failed: (track: TrackInfo, reason: string | null, message: string, limit: PlaybackLimit | null) => void
  /** 自己放完了，不是被切走的 */
  completed: (track: TrackInfo, durationMs: number) => void
  downloaded: (track: TrackInfo) => void
}

let watcher: PlayerWatcher | null = null
/** 只有有模组订阅时才会有人看 */
export const watchPlayer = (next: PlayerWatcher | null): void => { watcher = next }

export function reportFailed(track: TrackInfo | null, error: unknown, message: string): void {
  if (!watcher || !track) return
  const failure = error instanceof PlaybackFailure ? error : null
  watcher.failed(track, failure?.reason ?? null, message, failure?.details.limit ?? null)
}

export function reportCompleted(track: TrackInfo | null, durationMs: number): void {
  if (track) watcher?.completed(track, durationMs)
}

export const reportDownloaded = (track: TrackInfo): void => watcher?.downloaded(track)

/** 模组写在播放失败提示旁边的按钮。打开页面、网页和登录窗口的是别处，由它们登记进来 */
export type ModActionOpener = (action: ModAction) => { label: string, open: () => void } | null
let opener: ModActionOpener | null = null
export const setModActionOpener = (next: ModActionOpener | null): void => { opener = next }

export function failureAction(action: ModAction | null | undefined): ToastOptions | undefined {
  const button = action && opener?.(action)
  return button ? { duration: 6_000, action: { label: button.label, handler: button.open } } : undefined
}
