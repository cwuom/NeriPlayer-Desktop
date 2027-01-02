// 有模组订阅时才跟着看的那些变化。都要在 effectScope 里用，scope 停下时一起停
import { computed, effectScope, onScopeDispose, ref, watch, type ComputedRef, type EffectScope, type Ref } from 'vue'
import { hasHook, hookListeners } from '@/modules/mods/hooks'
import { usePlayerStore } from '@/stores/player'
import { createLogger } from '@/utils/logger'

const log = createLogger('mods')

/** 有模组订阅了 `hooks` 里的随便哪一个时才运行 `start`，都没有了就停下 */
export function whileWanted(hooks: readonly string[], start: () => void): void {
  let scope: EffectScope | null = null
  const stop = () => {
    scope?.stop()
    scope = null
  }
  watch(() => hooks.some(hasHook), (wanted) => {
    stop()
    if (!wanted) return
    scope = effectScope(true)
    scope.run(start)
  }, { immediate: true })
  onScopeDispose(stop)
}

/** 订阅了 `hook` 的是哪几个模组的哪一版 */
export const listenersOf = (hook: string): string => hookListeners(hook).map(mod => `${mod.manifest.id}/${mod.sha256}`).join('\n')

/** 会回答 `hook` 的模组。换了版本、改了设置也算变了，之前的回答要重新问 */
export const answeringOf = (hook: string): string =>
  hookListeners(hook).map(mod => `${mod.manifest.id}/${mod.sha256}/${mod.settingsRevision}`).join('\n')

/** 停下来 `ms` 以后才做一次，中间又来了就重新等 */
export function afterQuiet(ms: number, act: () => void): { go: () => void, cancel: () => void } {
  let timer: ReturnType<typeof setTimeout> | undefined
  const cancel = () => clearTimeout(timer)
  onScopeDispose(cancel)
  return {
    go: () => {
      cancel()
      timer = setTimeout(act, ms)
    },
    cancel,
  }
}

/** 每次开始都算新的一轮，返回的函数说这一轮还算不算数。scope 停下以后都不算 */
export function rounds(): () => () => boolean {
  let current = 0
  onScopeDispose(() => { current++ })
  return () => {
    const mine = ++current
    return () => mine === current
  }
}

/** `source` 变了以后，等真的开始放，再过 `ms` 才做。中间又变了就重新等 */
export function onceStarted(source: () => string, ms: number, act: (still: () => boolean) => Promise<void>): void {
  const player = usePlayerStore()
  const begin = rounds()
  let still = () => false
  let waiting = false
  const later = afterQuiet(ms, () => { act(still).catch(error => log.warn('mods were not asked about the queue:', error)) })
  const playing = () => player.isPlaying && !player.isLoadingAudio
  const check = () => {
    if (!waiting || !playing()) return
    waiting = false
    later.go()
  }
  watch(source, () => {
    still = begin()
    waiting = true
    later.cancel()
    check()
  }, { immediate: true })
  watch(playing, check)
}

/** 正在放的是哪一首。从播放历史放起的多集视频，每一集的编号都一样，只有歌单里的键不同 */
export function playingEntry(): string | null {
  const { currentTrack: song } = usePlayerStore()
  return song && `${song.id}|${song.playlistKey ?? ''}`
}

/** 换歌，或者重新放了一个队列。放的还是同一首时，后面排的已经换了，也要重新问 */
export const startedSong = (): string => `${playingEntry()}|${usePlayerStore().queueEpoch}`

type Target = Pick<EventTarget, 'addEventListener' | 'removeEventListener'>

/** 跟着浏览器事件变的值 */
export function listened<T>(target: Target, events: readonly string[], read: () => T): Ref<T> {
  const value = ref(read()) as Ref<T>
  const update = () => { value.value = read() }
  events.forEach(event => target.addEventListener(event, update))
  onScopeDispose(() => events.forEach(event => target.removeEventListener(event, update)))
  return value
}

export const pageVisible = (): Ref<boolean> => listened(document, ['visibilitychange'], () => document.visibilityState !== 'hidden')

/** 界面显示着或者正在放歌。两样都不是时，不为了说一件事去启动模组 */
export function appInUse(): ComputedRef<boolean> {
  const player = usePlayerStore()
  const visible = pageVisible()
  return computed(() => visible.value || player.isPlaying)
}
