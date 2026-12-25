// 把听过的歌记到平台的账号里。用户打开开关以后才记，而且只告诉这首歌自己的平台
import { effectScope, onScopeDispose, watch, type EffectScope } from 'vue'
import { callMod, reportToMod } from '@/modules/mods/api'
import { toModFailure } from '@/modules/mods/failure'
import { modSongRefOf } from '@/modules/mods/songRef'
import { syncs } from '@/modules/mods/source/syncs'
import type { TrackInfo } from '@/types/track'
import { watchFinished } from './app/finishedSongs'
import { useModsStore } from './index'
import { describeSong } from './songs'

/** 没有人在等结果，失败只写进日志，也不补记：补一次就可能多算一次 */
async function report(song: TrackInfo, playedMs: number, completed: boolean): Promise<void> {
  const ref = modSongRefOf(song)
  const mod = ref && useModsStore().find(ref.modId)
  if (!mod || !syncs(mod, 'plays')) return
  try {
    await callMod(ref.modId, 'source.played', { song: describeSong(song), playedMs, completed })
  } catch (error) {
    reportToMod(ref.modId, 'w', `played: ${toModFailure(error).message}`).catch(() => {})
  }
}

/** 没有人要时连播放进度都不用跟 */
export function reportPlays(): void {
  const mods = useModsStore()
  let scope: EffectScope | null = null
  watch(() => mods.running.some(mod => syncs(mod, 'plays')), (wanted) => {
    scope?.stop()
    scope = wanted ? effectScope(true) : null
    scope?.run(() => watchFinished(({ song, listenedMs, completed }) => { void report(song, Math.round(listenedMs), completed) }))
  }, { immediate: true })
  onScopeDispose(() => scope?.stop())
}
