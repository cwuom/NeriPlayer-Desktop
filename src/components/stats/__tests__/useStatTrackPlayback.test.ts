import { reactive } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackStat } from '@/stores/playbackStats'
import type { TrackInfo } from '@/types/track'
import { useStatTrackPlayback } from '../useStatTrackPlayback'

const mocks = vi.hoisted(() => ({
  player: null as { currentTrack: { id: string } | null, playAll: ReturnType<typeof vi.fn> } | null,
  fetch: null as ((keys: string[]) => Promise<unknown[]>) | null,
}))

vi.mock('@/stores/player', () => ({
  usePlayerStore: () => mocks.player,
  normalizeTrack: (raw: unknown) => raw,
}))
vi.mock('@/modules/playback/playbackStatTracks', () => ({
  fetchPlaybackStatTracks: (keys: string[]) => mocks.fetch!(keys),
}))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ show: vi.fn(), error: vi.fn() }) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))

function stat(id: string): TrackStat {
  return { id, identityKey: `key-${id}` } as TrackStat
}

function track(id: string): TrackInfo {
  return { id, title: id, artist: '', album: '', durationMs: 0, coverUrl: '', audioUrl: '', source: 'netease' } as TrackInfo
}

describe('useStatTrackPlayback.playStatList', () => {
  beforeEach(() => {
    mocks.player = reactive({ currentTrack: { id: 'old' }, playAll: vi.fn() })
  })

  it('queues the whole hot list and starts from the chosen track', async () => {
    mocks.fetch = async () => [track('a'), track('b')]
    const { playStatList } = useStatTrackPlayback()

    await playStatList([stat('a'), stat('b')], stat('b'))
    expect(mocks.player!.playAll).toHaveBeenCalledWith([track('a'), track('b')], 'b', undefined)
  })

  it('gives up when the user picked another song while the list was being restored', async () => {
    const pending = deferred<unknown[]>()
    mocks.fetch = () => pending.promise
    const { playStatList, startingIdentity } = useStatTrackPlayback()

    const started = playStatList([stat('a')])
    mocks.player!.currentTrack = { id: 'picked-elsewhere' }
    pending.resolve([track('a')])
    await started
    await flushPromises()

    expect(mocks.player!.playAll).not.toHaveBeenCalled()
    expect(startingIdentity.value).toBe('')
  })
})
