// 暂停、继续的原生命令。淡化走完原生端才改播放状态，这期间释放页面，
// 重建时接回的还是按下之前的状态，所以登记为页面工作，等它提交
import { invoke } from '@tauri-apps/api/core'
import { runPageWork } from '@/modules/persistence/pageWork'
import { useSettingsStore } from '@/stores/settings'

/** 按设置淡出后暂停，原生端停下后完成 */
export function sendPause(): Promise<void> {
  const { fadeIn, fadeOutDuration } = useSettingsStore()
  return runPageWork(() => fadeIn && fadeOutDuration > 0
    ? invoke<void>('pause_with_fade', { durationMs: Math.round(fadeOutDuration) })
    : invoke<void>('pause'))
}

/** 按设置淡入继续，原生端淡入结束后完成 */
export function sendResume(): Promise<void> {
  const { fadeIn, fadeInDuration } = useSettingsStore()
  return runPageWork(() => fadeIn && fadeInDuration > 0
    ? invoke<void>('resume_with_fade', { durationMs: Math.round(fadeInDuration) })
    : invoke<void>('resume'))
}
