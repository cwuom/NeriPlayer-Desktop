// 跟着播放走的几件要问模组的事：队列怎么排，下一首放什么，放完了接着放什么
import { onScopeDispose, watch } from 'vue'
import { listIn } from '@/modules/mods/app/answers'
import { keepingOwn, newSongs, placeOf } from '@/modules/mods/app/queues'
import { firstHookAnswer, foldHook } from '@/modules/mods/hooks'
import { isFields } from '@/modules/mods/read'
import type { InstalledMod } from '@/modules/mods/types'
import { usePlayerStore } from '@/stores/player'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { findSongs, shareSong, shareSongs } from '../songs'
import { everySong } from './context'
import { onceStarted, rounds, startedSong, whileWanted } from './follow'
import { queueIsShared, startedQueue } from './player'

const log = createLogger('mods')
/** 连着切歌时不必每一首都去问 */
const SETTLE_MS = 1_000
/** 比「下一首放什么」晚一点问，那边可能刚好排进了一首 */
const ENDING_SETTLE_MS = 2_000
const MAX_QUEUE = 5_000
const MAX_MORE = 200

/** 队列还在排的时候先等着。这时插一首进去，队列和拿去问的就不一样了，排好的只能丢掉 */
let arranging: Promise<void> = Promise.resolve()

async function songsIn(mod: InstalledMod, answer: unknown, limit: number): Promise<TrackInfo[]> {
  const chosen = listIn(answer, 'songs')
  if (!chosen) throw new Error('expected a list of songs')
  return (await findSongs(mod, chosen.slice(0, limit), everySong)).filter((song): song is TrackInfo => !!song)
}

const arrange = (songs: readonly TrackInfo[], playing: TrackInfo): Promise<readonly TrackInfo[]> =>
  foldHook('queue.transform', songs, async (mod, current, answer) => {
    const found = await songsIn(mod, answer, MAX_QUEUE)
    if (!found.length) return current
    // 模组可以不写正在放的歌。马上放回最前面，下一个模组才找得到它
    return placeOf(found, playing) >= 0 ? found : [playing, ...found]
  }, current => ({ songs: shareSongs(current), index: placeOf(current, playing) }))

/** 点的那首歌马上就放，队列随后换成排好的。模组自己放的队列不再拿去问，不然会没完没了 */
function arrangeQueues(): void {
  const player = usePlayerStore()
  const begin = rounds()
  // 没有人排队列的时候，记号没有人来认
  startedQueue.forget()

  async function look(songs: readonly TrackInfo[], playing: TrackInfo): Promise<void> {
    const still = begin()
    const arranged = await arrange(songs, playing)
    if (arranged !== songs && still() && !queueIsShared()) player.rearrangeQueue(songs, keepingOwn(songs, arranged))
  }

  watch(() => player.queueEpoch, () => {
    const songs = [...player.queue]
    const playing = songs[player.queueIndex]
    if (startedQueue.take(songs) || !playing || queueIsShared()) return
    arranging = look(songs, playing).catch(error => log.warn('the queue was not arranged:', error))
  })
}

/** 随机播放时下一首还没有定下来 */
function plannedNext(): TrackInfo | null {
  const { shuffleEnabled, queue, queueIndex } = usePlayerStore()
  return shuffleEnabled ? null : queue[queueIndex + 1] ?? null
}

/** 正在放的这一首，不该由模组挑下一首时是 null */
function songBeforeNext(): TrackInfo | null {
  const player = usePlayerStore()
  return queueIsShared() || player.repeatMode === 'one' ? null : player.currentTrack
}

/** 模组挑的那首。和正在放的、本来就在后面的一样时是 null，不用动 */
async function nextChosenByMod(song: TrackInfo, next: TrackInfo | null): Promise<TrackInfo | null> {
  const question = { song: shareSong(song), next: next && shareSong(next) }
  const chosen = await firstHookAnswer('player.beforeNext', question, async (mod, answer) => {
    const [found] = await findSongs(mod, [isFields(answer) ? answer.song ?? answer : answer], everySong)
    if (!found) throw new Error('unknown song')
    return found
  })
  const planned = next ? [song, next] : [song]
  return chosen && placeOf(planned, chosen) < 0 ? chosen : null
}

/** 提前问，等到这首放完才问会让两首歌之间断开 */
function chooseNextSongs(): void {
  const player = usePlayerStore()
  onceStarted(startedSong, SETTLE_MS, async (still) => {
    await arranging
    const song = still() ? songBeforeNext() : null
    if (!song) return
    const chosen = await nextChosenByMod(song, plannedNext())
    if (chosen && still() && !queueIsShared()) player.addToQueueNext(keepingOwn(player.queue, [chosen])[0])
  })
}

/** 队列是大家的，或者用户定了放完就停时，都不替他接着放 */
function isEnding(): boolean {
  const player = usePlayerStore()
  return player.queue.length > 0 && player.queueDisplayCurrentIndex === player.queueDisplayIndices.length - 1
    && player.repeatMode === 'off' && player.sleepTimerMode !== 'end_of_queue' && !queueIsShared()
}

/** 放到最后一首时就问，等放完再问会断开。每次放到结尾只问一次，用户自己加了歌或者打开循环就不用问了 */
function extendQueue(): void {
  const player = usePlayerStore()
  onceStarted(() => `${startedSong()}|${player.queue.length}|${player.repeatMode}`, ENDING_SETTLE_MS, async (still) => {
    const song = player.currentTrack
    if (!song || !isEnding()) return
    const more = await firstHookAnswer('queue.ending', { song: shareSong(song), size: player.queue.length }, async (mod, answer) => {
      const found = await songsIn(mod, answer, MAX_MORE)
      return found.length ? found : null
    })
    if (more && still() && isEnding()) newSongs(player.queue, more).forEach(track => player.addToQueueEnd(track))
  })
}

export function askWhilePlaying(): void {
  whileWanted(['queue.transform'], arrangeQueues)
  whileWanted(['player.beforeNext'], chooseNextSongs)
  whileWanted(['queue.ending'], extendQueue)
  onScopeDispose(() => { arranging = Promise.resolve() })
}
