import { onActivated, onBeforeUnmount, onDeactivated, onMounted, ref } from 'vue'
import { isTauri } from '@tauri-apps/api/core'
import { ModDropTracker, type ModDrop } from '@/modules/mods/manage/fileDrop'

/** 把 .zip 或 .js 拖进这一页时提示松手，松开后交给 `onDrop`。文件路径只有 webview 自己的事件拿得到 */
export function useModFileDrop(enabled: () => boolean, onDrop: (drop: ModDrop) => void) {
  const active = ref(false)
  let shown = true
  let disposed = false
  let unlisten: (() => void) | null = null
  const tracker = new ModDropTracker(() => shown && enabled())

  onActivated(() => { shown = true })
  onDeactivated(() => {
    shown = false
    tracker.handle({ type: 'leave' })
    active.value = false
  })

  onMounted(async () => {
    if (!isTauri()) return
    const { getCurrentWebview } = await import('@tauri-apps/api/webview')
    const stop = await getCurrentWebview().onDragDropEvent(({ payload }) => {
      const drop = tracker.handle(payload)
      active.value = tracker.active
      if (drop.path || drop.unsupported) onDrop(drop)
    })
    if (disposed) stop()
    else unlisten = stop
  })
  onBeforeUnmount(() => {
    disposed = true
    unlisten?.()
    unlisten = null
  })

  return active
}
