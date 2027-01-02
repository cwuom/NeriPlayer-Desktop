// 一直有个样子的那些：刚订阅时先说现在是什么样，之后有变化才说
import { onScopeDispose, ref, watch, type Ref } from 'vue'
import { reportAppStart } from '@/modules/mods/api'
import { emitHook } from '@/modules/mods/hooks'
import { modSongRefOf } from '@/modules/mods/songRef'
import { outputKind, qualityReport, timerReport } from '@/modules/mods/app/signals'
import { roundedVolume } from '@/modules/mods/app/volume'
import { usePlayerStore } from '@/stores/player'
import { useModsStore } from '../../index'
import { shareSong } from '../../songs'
import { createLogger } from '@/utils/logger'
import { afterQuiet, appInUse, listened, listenersOf, pageVisible, whileWanted } from '../follow'
import { currentLimit, limitReport } from '../player'

const log = createLogger('mods')

/** 音频信息分几步写进来，等它们都到齐 */
const QUALITY_QUIET_MS = 300
/** 换网络、换深浅色和切换窗口时会连着变几次 */
const DEVICE_QUIET_MS = 500

function quality(): object | null {
  const { currentTrack, currentStreamUrl, audioInfo } = usePlayerStore()
  if (!currentTrack || !currentStreamUrl || !audioInfo) return null
  const ref = modSongRefOf(currentTrack)
  const source = ref && useModsStore().find(ref.modId)?.contributions.source
  return { song: shareSong(currentTrack), ...qualityReport(audioInfo, source), ...limitReport(currentLimit()) }
}

const isDark = (): boolean => document.documentElement.classList.contains('dark-theme')

/** 深浅色最后都落在根节点的类名上，看它就不用再算一遍跟不跟随系统 */
function darkTheme(): Ref<boolean> {
  const dark = ref(isDark())
  const observer = new MutationObserver(() => { dark.value = isDark() })
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] })
  onScopeDispose(() => observer.disconnect())
  return dark
}

/** `open` 在有人订阅时才调用一次，返回读现在样子的函数，还说不出来时是 null */
function tellState(hook: string, quietMs: number, open: () => () => object | null): void {
  whileWanted([hook], () => {
    const read = open()
    const inUse = appInUse()
    let told = ''
    const tell = afterQuiet(quietMs, () => {
      const value = read()
      const text = value && JSON.stringify(value)
      if (!text || text === told) return
      told = text
      emitHook(hook, value)
    })
    // 应用没有打开也没有在放歌时，不为了说一次现状去启动模组
    let ready = false
    watch(() => listenersOf(hook), () => {
      told = ''
      ready = false
    }, { flush: 'sync' })
    watch([() => listenersOf(hook), inUse, () => JSON.stringify(read())], () => {
      ready ||= inUse.value
      if (ready) tell.go()
    }, { immediate: true })
  })
}

export function tellStates(): void {
  const player = usePlayerStore()
  tellState('player.mode', 0, () => () => ({ repeat: player.repeatMode, shuffle: player.shuffleEnabled, speed: player.playbackSpeed }))
  tellState('player.quality', QUALITY_QUIET_MS, () => quality)
  tellState('output.changed', 0, () => () => ({ output: outputKind(player.audioEffectsOutputDevice) }))
  tellState('volume.changed', 0, () => () => ({ volume: roundedVolume(player.volume) }))
  tellState('timer.changed', 0, () => () => timerReport(player.sleepTimerMode, player.sleepTimerTotalMs))
  tellState('network.changed', DEVICE_QUIET_MS, () => {
    const online = listened(window, ['online', 'offline'], () => navigator.onLine)
    return () => ({ network: online.value ? 'wifi' : 'offline', metered: false })
  })
  tellState('app.visible', DEVICE_QUIET_MS, () => {
    const visible = pageVisible()
    return () => ({ visible: visible.value })
  })
  tellState('app.theme', DEVICE_QUIET_MS, () => {
    const dark = darkTheme()
    return () => ({ dark: dark.value })
  })
}

/** 不看有没有人订阅，后来才装上的不能再收到。页面收进托盘后会重建，说没说过由后端记着 */
export function tellStart(): void {
  const mods = useModsStore()
  const inUse = appInUse()
  let told = false
  watch(() => mods.ready && inUse.value, (started) => {
    if (!started || told) return
    told = true
    reportAppStart().catch(error => log.warn('mods were not told about the start:', error))
  }, { immediate: true })
}
