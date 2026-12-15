import { onActivated, onBeforeUnmount, onDeactivated, onMounted, ref } from 'vue'
import { isTauri } from '@tauri-apps/api/core'
import { playlistFiles } from '@/modules/library/m3uPlaylists'

/**
 * 把 .m3u / .m3u8 文件拖进窗口时提示「松开导入为歌单」，松开后交给 onDrop（#101）。
 *
 * Tauri 默认接管窗口的文件拖放（Windows 上网页自己的 drop 事件拿不到文件路径），
 * 所以监听的是 webview 的拖放事件，而不是 DOM 的 dragover / drop。
 */

export type FileDragEvent =
  | { type: 'enter', paths: string[] }
  | { type: 'over' }
  | { type: 'drop', paths: string[] }
  | { type: 'leave' }

/** 不依赖 Vue 的状态机：只有拖进来的是播放列表、且当前可以导入时才亮提示 */
export function createPlaylistDropTracker(enabled: () => boolean) {
  let active = false
  return {
    get active() { return active },
    /** 返回松手时要导入的文件；其它事件返回空数组 */
    handle(event: FileDragEvent): string[] {
      switch (event.type) {
        case 'enter':
          active = enabled() && playlistFiles(event.paths).length > 0
          return []
        case 'over':
          return []
        case 'leave':
          active = false
          return []
        case 'drop': {
          active = false
          const files = playlistFiles(event.paths)
          return enabled() ? files : []
        }
      }
    },
  }
}

export function usePlaylistFileDrop(options: { enabled: () => boolean, onDrop: (paths: string[]) => void }) {
  const active = ref(false)
  // 音乐库页在 keep-alive 里：切到别的页面时只是停用、不卸载，监听还在。
  // 停用期间不接拖放，否则在别的页面拖进 M3U 也会悄悄建歌单
  let shown = true
  const tracker = createPlaylistDropTracker(() => shown && options.enabled())
  let unlisten: (() => void) | null = null
  let disposed = false

  onActivated(() => { shown = true })
  onDeactivated(() => {
    shown = false
    tracker.handle({ type: 'leave' })
    active.value = false
  })

  onMounted(async () => {
    if (!isTauri()) return
    const { getCurrentWebview } = await import('@tauri-apps/api/webview')
    const stop = await getCurrentWebview().onDragDropEvent((event) => {
      const files = tracker.handle(event.payload)
      active.value = tracker.active
      if (files.length) options.onDrop(files)
    })
    // 监听还没注册好组件就卸载了：立即注销，避免离开页面后仍然拦截拖放
    if (disposed) stop()
    else unlisten = stop
  })
  onBeforeUnmount(() => {
    disposed = true
    unlisten?.()
    unlisten = null
  })

  return { active }
}
