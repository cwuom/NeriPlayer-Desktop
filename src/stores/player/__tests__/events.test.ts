import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

type EventHandler = (event: { payload: unknown }) => void

const listeners = new Map<string, EventHandler>()

vi.mock('@tauri-apps/api/event', () => ({
  listen: async (event: string, handler: EventHandler) => {
    listeners.set(event, handler)
    return () => { listeners.delete(event) }
  },
}))

import { createPlayerEvents, type PlayerEventsContext } from '../events'

function setup(options: { playing: boolean, currentRequest: number }) {
  const isPlaying = ref(options.playing)
  const pause = vi.fn(async () => {})
  const noop = () => {}
  const ctx: PlayerEventsContext = {
    currentTrack: ref(null),
    isPlaying,
    audioLevel: ref(0),
    beatImpulse: ref(0),
    isCurrentRequest: token => token === options.currentRequest,
    isLoadedRequest: token => token === options.currentRequest,
    hasPendingSeek: () => false,
    isWithinSeekGuard: () => false,
    isInterpolating: () => false,
    _startInterpolationLoop: noop,
    shouldAcceptPositionAfterSeek: () => true,
    normalizePositionAfterPause: position => position,
    commitBackendPosition: noop,
    maybeAutoSkipBiliVideoInterval: () => false,
    maybePersistProgress: noop,
    recoverStalledPlayback: noop,
    handleTrackEnded: async () => {},
    resume: vi.fn(async () => {}),
    pause,
    togglePlayPause: vi.fn(async () => {}),
    next: vi.fn(async () => {}),
    previous: vi.fn(async () => {}),
    seekTo: vi.fn(async () => {}),
  }
  createPlayerEvents(ctx).initEvents()
  return { pause, isPlaying }
}

function emitOutputRemoved(requestGeneration: number) {
  listeners.get('player:output-device-removed')?.({ payload: { requestGeneration } })
}

describe('player events: output device removed', () => {
  beforeEach(() => listeners.clear())

  it('pauses as a safety action so a listen-together restriction cannot block it', () => {
    const { pause } = setup({ playing: true, currentRequest: 7 })
    emitOutputRemoved(7)
    expect(pause).toHaveBeenCalledOnce()
    expect(pause).toHaveBeenCalledWith('local_safety')
  })

  it('ignores a notice for a superseded playback request', () => {
    const { pause } = setup({ playing: true, currentRequest: 8 })
    emitOutputRemoved(7)
    expect(pause).not.toHaveBeenCalled()
  })

  it('does nothing when already paused', () => {
    const { pause } = setup({ playing: false, currentRequest: 7 })
    emitOutputRemoved(7)
    expect(pause).not.toHaveBeenCalled()
  })
})
