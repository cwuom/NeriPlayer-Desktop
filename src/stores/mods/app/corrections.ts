// 模组改正在放的歌显示的歌名、歌手和封面。只用来显示，存下来的仍是原来的
import { onScopeDispose, watch } from 'vue'
import { editedText } from '@/modules/mods/app/answers'
import { SongCorrections } from '@/modules/mods/app/corrections'
import type { Labels } from '@/modules/mods/app/labels'
import { foldHook } from '@/modules/mods/hooks'
import { fieldsOf, isFields } from '@/modules/mods/read'
import type { InstalledMod } from '@/modules/mods/types'
import { usePlayerStore } from '@/stores/player'
import type { TrackInfo } from '@/types/track'
import { artistTextOf, publicCover, shareSong, usableCover } from '../songs'
import { answeringOf, onceStarted, startedSong, whileWanted } from './follow'

const HOOKS = ['metadata.load', 'cover.load']
/** 放一个队列时，换歌和换队列紧挨着来，等这么一下就只问一次 */
const TOGETHER_MS = 50
const SETTLE_MS = 1_000

function newCover(mod: InstalledMod, value: unknown, shown: string): string | null {
  const url = editedText(value, publicCover(shown) ?? '')
  return url && (usableCover(mod, url) || null)
}

const named = (track: TrackInfo, labels: Partial<Record<keyof Labels, string | null>>): TrackInfo => {
  const changed = Object.entries(labels).filter(([, text]) => text)
  return changed.length ? { ...track, ...Object.fromEntries(changed) } : track
}

/** 换封面的钩子只能换封面 */
async function corrected(track: TrackInfo): Promise<TrackInfo> {
  const about = (current: TrackInfo) => ({ song: shareSong(current) })
  const titled = await foldHook('metadata.load', track, (mod, current, answer) => {
    const fields = fieldsOf(answer)
    return named(current, {
      title: editedText(fields.title, current.title), artist: editedText(artistTextOf(fields), current.artist),
      coverUrl: newCover(mod, fields.coverUrl, current.coverUrl),
    })
  }, about)
  return foldHook('cover.load', titled, (mod, current, answer) =>
    named(current, { coverUrl: newCover(mod, isFields(answer) ? answer.coverUrl : answer, current.coverUrl) }), about)
}

/** 装了新版本、改了设置或者停用了，都先改回原来的样子，再拿原来的歌名重新问 */
const answering = (): string => HOOKS.map(answeringOf).join('|')

const wait = (ms: number): Promise<void> => new Promise(resolve => setTimeout(resolve, ms))

function follow(): void {
  const player = usePlayerStore()
  const fresh = () => new SongCorrections(corrected, player.relabelTracks)
  let corrections = fresh()
  onceStarted(() => `${startedSong()}|${answering()}`, TOGETHER_MS, async (still) => {
    if (player.currentTrack) await corrections.correct(player.currentTrack, still)
    // 下一首提前问好，切过去时一开始就是对的
    await wait(SETTLE_MS)
    const next = still() && player.queue[player.queueIndex + 1]
    if (next) await corrections.correct(next, still)
  })
  watch(answering, () => {
    corrections.restore()
    corrections = fresh()
  }, { flush: 'sync' })
  onScopeDispose(() => corrections.restore())
}

export const correctSongs = (): void => whileWanted(HOOKS, follow)
