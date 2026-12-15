import { describe, expect, it, vi } from 'vitest'
import type { FileDragEvent } from '../usePlaylistFileDrop'

// 组件生命周期钩子按名字记下来，由测试决定何时触发；webview 拖放监听也由测试驱动
const hooks = vi.hoisted(() => new Map<string, Array<() => unknown>>())
const webview = vi.hoisted(() => ({ handler: null as ((event: { payload: FileDragEvent }) => void) | null, stopped: 0 }))
vi.mock('vue', async (original) => {
  const vue = await original<typeof import('vue')>()
  const record = (name: string) => (callback: () => unknown) => { hooks.set(name, [...(hooks.get(name) ?? []), callback]) }
  return {
    ...vue,
    onMounted: record('mounted'),
    onBeforeUnmount: record('beforeUnmount'),
    onActivated: record('activated'),
    onDeactivated: record('deactivated'),
  }
})
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, invoke: vi.fn() }))
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async (handler: (event: { payload: FileDragEvent }) => void) => {
      webview.handler = handler
      return () => { webview.stopped++ }
    },
  }),
}))

const { createPlaylistDropTracker, usePlaylistFileDrop } = await import('../usePlaylistFileDrop')
const run = async (name: string) => { for (const callback of hooks.get(name) ?? []) await callback() }

describe('createPlaylistDropTracker', () => {
  it('lights up only for playlist files and hands them over on drop', () => {
    const tracker = createPlaylistDropTracker(() => true)
    tracker.handle({ type: 'enter', paths: ['/music/cover.jpg', '/music/Road Trip.M3U8', '/music/old.m3u'] })
    expect(tracker.active).toBe(true)
    expect(tracker.handle({ type: 'over' })).toEqual([])
    expect(tracker.active).toBe(true)
    expect(tracker.handle({ type: 'drop', paths: ['/music/cover.jpg', '/music/Road Trip.M3U8', '/music/old.m3u'] }))
      .toEqual(['/music/Road Trip.M3U8', '/music/old.m3u'])
    expect(tracker.active).toBe(false)
  })

  it('ignores drags without playlists and cancelled drags', () => {
    const tracker = createPlaylistDropTracker(() => true)
    tracker.handle({ type: 'enter', paths: ['C:\\Music\\song.flac'] })
    expect(tracker.active).toBe(false)
    expect(tracker.handle({ type: 'drop', paths: ['C:\\Music\\song.flac'] })).toEqual([])
    tracker.handle({ type: 'enter', paths: ['C:\\Music\\list.m3u8'] })
    tracker.handle({ type: 'leave' })
    expect(tracker.active).toBe(false)
  })

  it('stays quiet while importing is not possible', () => {
    let enabled = false
    const tracker = createPlaylistDropTracker(() => enabled)
    tracker.handle({ type: 'enter', paths: ['/a.m3u'] })
    expect(tracker.active).toBe(false)
    expect(tracker.handle({ type: 'drop', paths: ['/a.m3u'] })).toEqual([])
    enabled = true
    expect(tracker.handle({ type: 'drop', paths: ['/a.m3u', '/a.m3u'] })).toEqual(['/a.m3u'])
  })
})

describe('usePlaylistFileDrop', () => {
  it('ignores drops while the cached library page is hidden', async () => {
    hooks.clear()
    const dropped: string[][] = []
    const { active } = usePlaylistFileDrop({ enabled: () => true, onDrop: paths => dropped.push(paths) })
    await run('mounted')
    await run('activated')
    const send = (payload: FileDragEvent) => webview.handler!({ payload })

    send({ type: 'enter', paths: ['/a.m3u'] })
    expect(active.value).toBe(true)
    // 拖到一半切去别的页面：提示收起，松手也不导入
    await run('deactivated')
    expect(active.value).toBe(false)
    send({ type: 'drop', paths: ['/a.m3u'] })
    send({ type: 'enter', paths: ['/b.m3u'] })
    expect(active.value).toBe(false)
    send({ type: 'drop', paths: ['/b.m3u'] })
    expect(dropped).toEqual([])

    // 回到音乐库后照常导入
    await run('activated')
    send({ type: 'enter', paths: ['/c.m3u'] })
    expect(active.value).toBe(true)
    send({ type: 'drop', paths: ['/c.m3u'] })
    expect(dropped).toEqual([['/c.m3u']])

    const stoppedBefore = webview.stopped
    await run('beforeUnmount')
    expect(webview.stopped).toBe(stoppedBefore + 1)
  })
})
