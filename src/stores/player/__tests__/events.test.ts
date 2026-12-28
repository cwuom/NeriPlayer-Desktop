import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref, watch } from 'vue'
import { liveSound } from '@/modules/mods/look/liveSound'

vi.mock('@/modules/mods/look/liveSound', () => ({ liveSound: { observeGeneration: vi.fn() } }))

type EventHandler = (event: { payload: unknown }) => unknown

const listeners = new Map<string, EventHandler>()
const invoke = vi.fn()
const reportRejectedPlaybackStream = vi.fn()

vi.mock('@tauri-apps/api/event', () => ({
  listen: async (event: string, handler: EventHandler) => {
    listeners.set(event, handler)
    return () => { listeners.delete(event) }
  },
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
}))

vi.mock('@/modules/playback/playbackSource', () => ({
  reportRejectedPlaybackStream: (...args: unknown[]) => reportRejectedPlaybackStream(...args),
}))

import type { TrackInfo } from '@/types/track'
import { createPlayerEvents, type PlayerEventsContext } from '../events'

function setup(options: { playing: boolean, currentRequest: number, track?: TrackInfo, streamUrl?: string }) {
  const isPlaying = ref(options.playing)
  const commandSequence = ref(0)
  const pause = vi.fn(async () => {})
  const markNeedsReload = vi.fn()
  const recoverStalledPlayback = vi.fn()
  const adoptVolume = vi.fn()
  const noop = () => {}
  const ctx: PlayerEventsContext = {
    currentTrack: ref(options.track ?? null),
    currentStreamUrl: ref(options.streamUrl ?? null),
    isPlaying,
    audioLevel: ref(0),
    beatImpulse: ref(0),
    isCurrentRequest: token => token === options.currentRequest,
    isLoadedRequest: token => token === options.currentRequest,
    lastCommandSequence: () => commandSequence.value,
    isAwaitingFreshUrl: () => false,
    markNeedsReload,
    hasPendingSeek: () => false,
    isWithinSeekGuard: () => false,
    isInterpolating: () => false,
    _startInterpolationLoop: noop,
    shouldAcceptPositionAfterSeek: () => true,
    normalizePositionAfterPause: position => position,
    commitBackendPosition: noop,
    maybeAutoSkipBiliVideoInterval: () => false,
    maybePersistProgress: noop,
    recoverStalledPlayback,
    handleTrackEnded: async () => {},
    resume: vi.fn(async () => {}),
    pause,
    togglePlayPause: vi.fn(async () => {}),
    next: vi.fn(async () => {}),
    previous: vi.fn(async () => {}),
    seekTo: vi.fn(async () => {}),
    adoptVolume,
  }
  const events = createPlayerEvents(ctx)
  events.initEvents()
  return { events, pause, isPlaying, commandSequence, markNeedsReload, recoverStalledPlayback, adoptVolume }
}

function flushPromises() {
  return new Promise(resolve => setTimeout(resolve, 0))
}

async function emitOutputRemoved(requestGeneration: number) {
  await listeners.get('player:output-device-removed')?.({ payload: { requestGeneration } })
  await flushPromises()
}

describe('player events: live sound generation', () => {
  it('forwards native output session changes to the shared sound feed immediately', () => {
    setup({ playing: true, currentRequest: 7 })
    listeners.get('player:live-sound-generation')?.({ payload: { generation: 13 } })
    expect(liveSound.observeGeneration).toHaveBeenCalledWith(13)
    listeners.get('player:live-sound-generation')?.({ payload: { generation: null } })
    expect(liveSound.observeGeneration).toHaveBeenCalledWith(null)
  })
})

describe('player events: output device removed', () => {
  beforeEach(() => {
    listeners.clear()
    invoke.mockReset()
    invoke.mockResolvedValue(true)
  })

  it('pauses as a safety action once the backend confirms it is still paused', async () => {
    const { pause } = setup({ playing: true, currentRequest: 7 })
    await emitOutputRemoved(7)
    expect(invoke).toHaveBeenCalledWith('confirm_output_removed_pause', { requestGeneration: 7 })
    expect(pause).toHaveBeenCalledOnce()
    expect(pause).toHaveBeenCalledWith('local_safety')
  })

  it('keeps a resume that reached the backend after the notice was emitted', async () => {
    invoke.mockResolvedValue(false)
    const { pause } = setup({ playing: true, currentRequest: 7 })
    await emitOutputRemoved(7)
    expect(pause).not.toHaveBeenCalled()
  })

  it('still syncs the pause when a seek lands while the confirmation is in flight', async () => {
    const { pause, commandSequence } = setup({ playing: true, currentRequest: 7 })
    // seek 不改变后端的暂停态，重新确认后仍应同步暂停
    invoke.mockImplementationOnce(async () => {
      commandSequence.value++
      return true
    })
    await emitOutputRemoved(7)
    expect(invoke).toHaveBeenCalledTimes(2)
    expect(pause).toHaveBeenCalledWith('local_safety')
  })

  it('keeps a resume issued while the confirmation is in flight', async () => {
    const { pause, commandSequence } = setup({ playing: true, currentRequest: 7 })
    invoke
      .mockImplementationOnce(async () => {
        commandSequence.value++
        return true
      })
      .mockResolvedValueOnce(false)
    await emitOutputRemoved(7)
    expect(pause).not.toHaveBeenCalled()
  })

  it('gives up when playback controls keep arriving during confirmation', async () => {
    const { pause, commandSequence } = setup({ playing: true, currentRequest: 7 })
    invoke.mockImplementation(async () => {
      commandSequence.value++
      return true
    })
    await emitOutputRemoved(7)
    expect(invoke).toHaveBeenCalledTimes(3)
    expect(pause).not.toHaveBeenCalled()
  })

  it('still pauses for safety when the confirmation fails', async () => {
    invoke.mockRejectedValue(new Error('ipc closed'))
    const { pause } = setup({ playing: true, currentRequest: 7 })
    await emitOutputRemoved(7)
    expect(pause).toHaveBeenCalledWith('local_safety')
  })

  it('ignores a notice for a superseded playback request', async () => {
    const { pause } = setup({ playing: true, currentRequest: 8 })
    await emitOutputRemoved(7)
    expect(invoke).not.toHaveBeenCalled()
    expect(pause).not.toHaveBeenCalled()
  })

  it('holds a notice that arrives before startup commits isPlaying', async () => {
    const { pause, isPlaying } = setup({ playing: false, currentRequest: 7 })
    await emitOutputRemoved(7)
    expect(invoke).not.toHaveBeenCalled()

    // play() 提交后后端仍停在拔出造成的暂停上：补做同步。
    // 确认推迟到下一个任务，让同步发出的继续命令先到后端
    isPlaying.value = true
    expect(invoke).not.toHaveBeenCalled()
    await flushPromises()
    expect(invoke).toHaveBeenCalledWith('confirm_output_removed_pause', { requestGeneration: 7 })
    expect(pause).toHaveBeenCalledWith('local_safety')
  })

  it('drops a held notice once the user resumed on purpose', async () => {
    const { pause, isPlaying } = setup({ playing: false, currentRequest: 7 })
    await emitOutputRemoved(7)
    invoke.mockResolvedValue(false)
    isPlaying.value = true
    await flushPromises()
    expect(pause).not.toHaveBeenCalled()

    // 已经消费过，之后再暂停/继续不会重复处理
    invoke.mockClear()
    isPlaying.value = false
    isPlaying.value = true
    await flushPromises()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('marks the current track for reload when its output session was lost', async () => {
    const { markNeedsReload } = setup({ playing: false, currentRequest: 7 })
    await listeners.get('player:output-session-lost')?.({ payload: { requestGeneration: 6 } })
    expect(markNeedsReload).not.toHaveBeenCalled()
    await listeners.get('player:output-session-lost')?.({ payload: { requestGeneration: 7 } })
    expect(markNeedsReload).toHaveBeenCalledOnce()
  })
})

describe('player events: track ended', () => {
  it('reports where the engine stopped together with the end', () => {
    const { events } = setup({ playing: true, currentRequest: 7 })
    const ends: number[] = []
    watch(events.nativeTrackEndCount, () => ends.push(events.nativeTrackEndPositionMs.value), { flush: 'sync' })
    const payload = { requestGeneration: 7, endedTransition: 1, positionMs: 19_800, durationMs: 20_000 }
    listeners.get('player:track-ended')?.({ payload })
    listeners.get('player:position')?.({ payload })
    listeners.get('player:track-ended')?.({ payload: { ...payload, requestGeneration: 6, endedTransition: 2, positionMs: 5 } })
    expect(ends).toEqual([19_800])
  })
})

describe('player events: playback stalled', () => {
  const track: TrackInfo = {
    id: 'youtube:fixture-video',
    title: 'fixture',
    artist: 'fixture',
    album: '',
    durationMs: 180_000,
    coverUrl: '',
    audioUrl: '',
    source: 'youtube',
  }
  const streamUrl = 'https://rr1---sn.googlevideo.com/videoplayback?c=WEB_REMIX&pot=fixture'

  beforeEach(() => {
    listeners.clear()
    reportRejectedPlaybackStream.mockReset()
  })

  it('hands a stream the remote forbade back to the resolver before retrying', async () => {
    const { recoverStalledPlayback } = setup({ playing: true, currentRequest: 7, track, streamUrl })
    await listeners.get('player:playback-stalled')?.({
      payload: { positionMs: 52_000, requestGeneration: 7, forbidden: true },
    })
    expect(reportRejectedPlaybackStream).toHaveBeenCalledWith(track, streamUrl)
    expect(recoverStalledPlayback).toHaveBeenCalledWith(52_000)
    expect(reportRejectedPlaybackStream.mock.invocationCallOrder[0])
      .toBeLessThan(recoverStalledPlayback.mock.invocationCallOrder[0])
  })

  it('retries an ordinary stall without reporting the stream', async () => {
    const { recoverStalledPlayback } = setup({ playing: true, currentRequest: 7, track, streamUrl })
    await listeners.get('player:playback-stalled')?.({
      payload: { positionMs: 1_000, requestGeneration: 7, forbidden: false },
    })
    await listeners.get('player:playback-stalled')?.({
      payload: { positionMs: 2_000, requestGeneration: 6, forbidden: true },
    })
    expect(reportRejectedPlaybackStream).not.toHaveBeenCalled()
    expect(recoverStalledPlayback).toHaveBeenCalledOnce()
    expect(recoverStalledPlayback).toHaveBeenCalledWith(1_000)
  })
})

// 回归 #148：桌面环境写入的音量后端已经生效，页面只跟着显示，再下发一次会和后续拖动互相覆盖
describe('player events: volume changed by the desktop', () => {
  beforeEach(() => {
    listeners.clear()
    invoke.mockReset()
  })

  it('adopts the new volume without sending it back', async () => {
    const { adoptVolume } = setup({ playing: true, currentRequest: 1 })
    await listeners.get('media:volume-changed')?.({ payload: { volume: 0.35 } })
    expect(adoptVolume).toHaveBeenCalledExactlyOnceWith(0.35)
    expect(invoke).not.toHaveBeenCalled()
  })
})
