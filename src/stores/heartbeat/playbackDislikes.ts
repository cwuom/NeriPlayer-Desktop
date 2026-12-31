import { computed, onScopeDispose, ref, watch, type Ref } from 'vue'
import { DislikeRules, entryKey, filterDisliked, songDislikeKeys } from '@/modules/netease/dislikeRules'
import { firstPlayable, NO_SKIPS, type QueueSkips } from '@/modules/playback/playbackQueue'
import { recordDislikeOutcome } from '@/stores/heartbeat/dislikeOutcome'
import { useDislikesStore } from '@/stores/heartbeat/dislikes'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { lanTakeover } from '@/stores/player/lanTakeover'
import type { PlayerCoreState } from '@/stores/player/types'
import type { TrackInfo } from '@/types/track'

const NOTHING = new DislikeRules([])
/** setTimeout 装不下更长的等待，到时再接着等 */
const LONGEST_WAIT_MS = 2 ** 31 - 1

/** 按天数屏蔽的到期时名单本身不会变，要自己等着。每到期一次加一 */
export function countExpirations(rules: () => DislikeRules): Readonly<Ref<number>> {
  const expirations = ref(0)
  let timer: ReturnType<typeof setTimeout> | undefined
  watch([rules, expirations], () => {
    clearTimeout(timer)
    const now = Date.now()
    const deadline = rules().nextDeadline(now)
    if (deadline !== null) timer = setTimeout(() => { expirations.value++ }, Math.min(deadline - now, LONGEST_WAIT_MS))
  }, { immediate: true, flush: 'sync' })
  onScopeDispose(() => clearTimeout(timer))
  return expirations
}

/** 和别人一起听时队列是大家的，不能按一个人的名单跳 */
export function inSharedRoom(): boolean {
  return !!useListenTogetherStore().roomId || lanTakeover() !== null
}

/**
 * 「不喜欢」名单对播放队列和电台的作用（对齐 Android PlaybackDislikes）：切歌时跳过名单里的歌，电台补歌也不要它们。
 * 只跳过，不改队列也不改歌单；用户自己点的那一首照常播放。心动模式总是按名单来，不看这里的开关
 */
export function createPlaybackDislikes({
  settings, queue, queueIndex, nextQueueOffset, shuffleEnabled, shuffleBag, shuffleFuture,
}: Pick<PlayerCoreState, 'settings' | 'queue' | 'queueIndex' | 'nextQueueOffset' | 'shuffleEnabled' | 'shuffleBag' | 'shuffleFuture'>) {
  const rules = computed(() => {
    const dislikes = useDislikesStore()
    return settings.dislikeListInPlaybackEnabled && dislikes.entries.length > 0 ? dislikes.rules : NOTHING
  })
  const expirations = countExpirations(() => rules.value)

  /** 拦着的歌可能变了，之前算好的下一首和剩余数量要重新算 */
  const dislikeRevision = computed(() => ({ rules: rules.value, expirations: expirations.value }))

  function blocks(track: TrackInfo): boolean {
    return !rules.value.isEmpty && rules.value.blocking(songDislikeKeys(track), Date.now()) !== undefined
  }

  /** 整个队列都在名单里时一首也不跳：只能是用户自己选来听的，跳的话放完一首就停了 */
  function queueSkips(tracks: readonly TrackInfo[] = queue.value): QueueSkips {
    if (dislikeRevision.value.rules.isEmpty || inSharedRoom()) return NO_SKIPS
    let skipsNothing: boolean | undefined
    return index => !!tracks[index] && blocks(tracks[index]) && !(skipsNothing ??= tracks.every(blocks))
  }

  /** 随机播放接下来依次轮到的位置 */
  function upcomingShuffled(): number[] {
    return [...shuffleFuture.value].reverse().concat(shuffleBag.value)
  }

  /** 不回到开头时接下来播哪个位置，后面没有要播的歌就是 -1 */
  function indexAhead(skips: QueueSkips = queueSkips()): number {
    return shuffleEnabled.value
      ? upcomingShuffled().find(index => !skips(index)) ?? -1
      : firstPlayable(queueIndex.value + nextQueueOffset.value, queue.value.length, skips)
  }

  /** 按实际播放顺序，当前歌后面还有几首会播；当前歌不在队列里时为 null */
  function remainingInQueue(): number | null {
    const current = queueIndex.value
    if (current < 0 || current >= queue.value.length) return null
    const skips = queueSkips()
    const upcoming = shuffleEnabled.value ? upcomingShuffled() : [...queue.value.keys()].slice(current + 1)
    return upcoming.filter(index => !skips(index)).length
  }

  /** 正拦着歌的是哪些条目，用来看之后有没有放出来的 */
  function blockedKeys(): ReadonlySet<string> {
    return rules.value.blockedKeys(Date.now())
  }

  /** `held` 被名单拦下、`used` 用上了，这时才记一次跳过。`counted` 里的条目已经算过，不再算，新算的记进去 */
  function settleDislikes(held: readonly TrackInfo[], used: readonly TrackInfo[], counted = new Set<string>()) {
    if (rules.value.isEmpty) return
    const now = Date.now()
    const screen = (tracks: readonly TrackInfo[]) =>
      filterDisliked(tracks.map(item => ({ item, keys: songDislikeKeys(item) })), rules.value, now)
    // 整个队列都在名单里时会照常播放一首拦着的歌，它没有被跳过
    const rejected = screen(held).rejected.filter(entry => !counted.has(entryKey(entry)))
    for (const entry of rejected) counted.add(entryKey(entry))
    void recordDislikeOutcome({ rejected, released: screen(used).released }, used)
  }

  /** 切歌时越过了 `passed`，接着播 `playing`；后面没有要播的歌、停下时 `playing` 是 null */
  function recordPassed(passed: readonly TrackInfo[], playing: TrackInfo | null) {
    if (!rules.value.isEmpty && !inSharedRoom()) settleDislikes(passed, playing ? [playing] : [])
  }

  /** 后面只剩要跳过的歌，播到这里停下了。它们也轮到过，不算的话排在最后的歌次数永远用不完 */
  function recordQueueEnd() {
    const rest = shuffleEnabled.value
      ? upcomingShuffled().map(index => queue.value[index])
      : queue.value.slice(queueIndex.value + nextQueueOffset.value)
    if (rest.length > 0) recordPassed(rest, null)
  }

  return {
    dislikeRevision, blocks, blockedKeys, queueSkips, upcomingShuffled, indexAhead, remainingInQueue,
    settleDislikes, recordPassed, recordQueueEnd,
  }
}

export type PlaybackDislikes = ReturnType<typeof createPlaybackDislikes>
