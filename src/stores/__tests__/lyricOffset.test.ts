import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive, watch } from 'vue'
import type { TrackInfo } from '@/types/track'
import type { UserDataSnapshot } from '@/modules/persistence/userData'
import { rememberLyricSource } from '@/modules/lyrics/lyricSource'
import { useLyricOffsetStore } from '@/stores/lyricOffset'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import { flushPromises } from './storeTestUtils'

interface SettingsStub {
  isHydrated: boolean
  cloudMusicOffset: number
  qqMusicOffset: number
  kugouOffset: number
  lrclibOffset: number
  amllTtmlOffset: number
  biliCcSubtitleOffset: number
}

interface PlayerStub {
  currentTrack: TrackInfo | null
  patchCurrentTrackSyncPayload: (payload: Record<string, unknown>) => void
}

const mocks = vi.hoisted(() => ({
  settings: null as SettingsStub | null,
  player: null as PlayerStub | null,
  preloaded: null as UserDataSnapshot | null,
  failing: false,
  payloadFailing: false,
  hold: null as ((command: string, args: Record<string, unknown>) => Promise<void>) | null,
  persisted: [] as Array<{ command: string; args: Record<string, unknown> }>,
  payloadWrites: [] as Array<Record<string, unknown> | null | undefined>,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: async (command: string) => { throw new Error(`unexpected invoke: ${command}`) },
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => mocks.settings }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))
vi.mock('@/modules/lyrics/syncTrackPayload', () => ({
  persistTrackSyncPayload: async (track: TrackInfo | null) => {
    mocks.payloadWrites.push(track?.syncPayload)
    return mocks.payloadFailing ? null : 1
  },
}))
vi.mock('@/modules/persistence/userData', () => ({
  LEGACY_LYRIC_OFFSETS_KEY: 'neri.lyric-user-offsets',
  preloadedUserData: () => mocks.preloaded,
  persistUserData: async (command: string, args: Record<string, unknown>) => {
    if (mocks.failing) throw new Error('disk full')
    if (mocks.hold) await mocks.hold(command, args)
    mocks.persisted.push({ command, args })
  },
}))

const OFFSETS_KEY = 'neri.lyric-user-offsets'
const META_KEY = 'neri:lyric-offset-meta'
const LEGACY_SOURCES_KEY = 'neri:lyric-offset-sources'

function track(id: string, overrides: Partial<TrackInfo> = {}): TrackInfo {
  return { id, title: `title ${id}`, artist: 'artist', album: '', durationMs: 1000, coverUrl: '', audioUrl: '', ...overrides }
}

function snapshot(lyricOffsets: Record<string, number>): UserDataSnapshot {
  return {
    playbackState: null,
    history: { entries: [], deletions: [] },
    lyricOffsets,
    migrated: { playbackState: true, history: true, lyricOffsets: true, dislikedSongs: true },
  }
}

describe('lyricOffset store', () => {
  let storage: MemoryStorage
  let settings: SettingsStub
  let player: PlayerStub
  const remembered: TrackInfo[] = []

  const storedOffsets = () => JSON.parse(storage.getItem(OFFSETS_KEY) ?? 'null') as Record<string, number> | null

  function showLyricsFrom(target: TrackInfo, source: string) {
    remembered.push(target)
    rememberLyricSource(target, source)
  }

  async function hydrate() {
    settings.isHydrated = true
    await flushPromises()
  }

  beforeEach(() => {
    storage = new MemoryStorage()
    vi.stubGlobal('localStorage', storage)
    settings = reactive<SettingsStub>({
      isHydrated: false, cloudMusicOffset: 1000, qqMusicOffset: 500, kugouOffset: 0, lrclibOffset: 0, amllTtmlOffset: 200, biliCcSubtitleOffset: 0,
    })
    mocks.settings = settings
    player = reactive<PlayerStub>({
      currentTrack: null,
      patchCurrentTrackSyncPayload: (payload) => {
        if (player.currentTrack) player.currentTrack = { ...player.currentTrack, syncPayload: payload }
      },
    })
    mocks.player = player
    mocks.preloaded = null
    mocks.persisted = []
    mocks.failing = false
    mocks.payloadFailing = false
    mocks.hold = null
    mocks.payloadWrites = []
    setActivePinia(createPinia())
  })

  afterEach(() => {
    // 歌词来源表是模块级状态，逐个清掉，避免影响后面的用例
    for (const target of remembered.splice(0)) rememberLyricSource(target, null)
    vi.unstubAllGlobals()
  })

  describe('loading', () => {
    it('sanitizes the stored per-track deltas but keeps a zero that records a reset', () => {
      storage.setItem(OFFSETS_KEY, JSON.stringify({ 'netease:1': 200, 'netease:2': 0, 'qq:3': '150.4', '': 5, 'x:4': 99_999, 'x:5': 'abc' }))

      expect(useLyricOffsetStore().offsets).toEqual({ 'netease:1': 200, 'netease:2': 0, 'qq:3': 150, 'x:4': 30_000 })
    })

    it('falls back to an empty table when the stored value is corrupt', () => {
      storage.setItem(OFFSETS_KEY, '{oops')
      expect(useLyricOffsetStore().offsets).toEqual({})
    })

    it('reads the database snapshot instead of localStorage when available', () => {
      storage.setItem(OFFSETS_KEY, JSON.stringify({ 'netease:1': 200 }))
      mocks.preloaded = snapshot({ 'netease:9': 300 })

      expect(useLyricOffsetStore().offsets).toEqual({ 'netease:9': 300 })
    })
  })

  describe('effective offset', () => {
    it('adds the per-track delta to the default of the source', () => {
      storage.setItem(OFFSETS_KEY, JSON.stringify({ 'netease:1': 200 }))
      const offsets = useLyricOffsetStore()

      expect(offsets.effectiveOffsetMs(track('netease:1'))).toBe(1200)
      expect(offsets.effectiveOffsetMs(track('netease:2'))).toBe(1000)
      expect(offsets.effectiveOffsetMs(track('qq:2'))).toBe(500)
    })

    it('follows the lyric source being shown for tracks that were never adjusted', () => {
      const offsets = useLyricOffsetStore()
      const ttml = track('netease:ttml')
      showLyricsFrom(ttml, 'AMLL_TTML')

      expect(offsets.offsetSourceFor(ttml)).toBe('amll_ttml')
      expect(offsets.effectiveOffsetMs(ttml)).toBe(200)
      expect(offsets.offsetSourceIsGuessed(ttml)).toBe(false)
    })

    it('flags the NetEase default as a guess for platforms without known lyric sources', () => {
      const offsets = useLyricOffsetStore()

      expect(offsets.offsetSourceIsGuessed(track('youtube:abc'))).toBe(true)
      expect(offsets.offsetSourceIsGuessed(track('netease:1'))).toBe(false)
      expect(offsets.effectiveOffsetMs(track('youtube:abc'))).toBe(1000)
    })

    it('uses the delta Android wrote into the sync payload unless a local value exists', () => {
      const offsets = useLyricOffsetStore()
      const synced = track('netease:7', { syncPayload: { user_lyric_offset_ms: '400' } })

      expect(offsets.getUserOffsetMs(synced)).toBe(400)
      expect(offsets.effectiveOffsetMs(synced)).toBe(1400)

      offsets.setUserOffsetMs(synced, -100)
      expect(offsets.getUserOffsetMs(synced)).toBe(-100)
    })

    it('keeps an adjusted track on the source it was calibrated against, including legacy records', () => {
      storage.setItem(OFFSETS_KEY, JSON.stringify({ 'netease:9': 100 }))
      storage.setItem(LEGACY_SOURCES_KEY, JSON.stringify({ 'netease:9': 'qq', 'netease:8': 'bogus' }))
      const offsets = useLyricOffsetStore()
      const target = track('netease:9')
      showLyricsFrom(target, 'kugou')

      expect(offsets.offsetSourceFor(target)).toBe('qq')
      expect(offsets.effectiveOffsetMs(target)).toBe(600)
    })
  })

  describe('editing', () => {
    it('stores the difference from the default and a zero when it matches the default again', () => {
      const offsets = useLyricOffsetStore()
      const target = track('netease:1')

      offsets.setEffectiveOffsetMs(target, 1300.4)
      expect(offsets.getUserOffsetMs(target)).toBe(300)
      expect(storedOffsets()).toEqual({ 'netease:1': 300 })
      expect(JSON.parse(storage.getItem(META_KEY) ?? '{}')['netease:1']).toMatchObject({ source: 'netease' })

      offsets.setEffectiveOffsetMs(target, 1000)
      expect(offsets.offsets).toEqual({ 'netease:1': 0 })
      expect(storedOffsets()).toEqual({ 'netease:1': 0 })
      // 播放历史里的副本还带着旧偏移，重新打开应用后也不能再生效
      const played = track('netease:1', { syncPayload: { userLyricOffsetMs: 300 } })
      expect(offsets.getUserOffsetMs(played)).toBe(0)
      setActivePinia(createPinia())
      expect(useLyricOffsetStore().getUserOffsetMs(played)).toBe(0)

      offsets.setEffectiveOffsetMs(track('netease:2'), 1000)
      expect(offsets.offsets).toEqual({ 'netease:1': 0 })
    })

    it('clamps extreme values and ignores tracks without an identity', () => {
      const offsets = useLyricOffsetStore()

      offsets.setUserOffsetMs(track('netease:1'), 1e9)
      offsets.setUserOffsetMs(track('', { playlistKey: '  ' }), 100)

      expect(offsets.offsets).toEqual({ 'netease:1': 30_000 })
    })

    it('writes the delta into the playing track payload for sync', () => {
      const current = track('netease:1', { syncPayload: { id: '1', sync_metadata_version: 0, user_lyric_offset_ms: 9, addedAt: 5, customName: 'old' } })
      player.currentTrack = current
      const offsets = useLyricOffsetStore()

      offsets.setUserOffsetMs(current, 250)

      expect(player.currentTrack?.syncPayload).toEqual({ id: '1', userLyricOffsetMs: 250, syncMetadataVersion: 1, addedAt: 5, customName: 'old' })
      // 从播放历史放起的歌，别的几项可能比歌单里的旧
      expect(mocks.payloadWrites).toEqual([{ id: '1', userLyricOffsetMs: 250 }])
    })

    it('keeps a synced offset reset although it was never adjusted here', () => {
      mocks.preloaded = snapshot({})
      const played = track('netease:1', { syncPayload: { userLyricOffsetMs: 500 } })
      player.currentTrack = { ...played }
      const offsets = useLyricOffsetStore()
      offsets.setUserOffsetMs(player.currentTrack, 0)

      // 播放历史里的那一份还带着旧偏移
      expect(offsets.getUserOffsetMs(played)).toBe(0)
      // 没有偏移的歌恢复默认，不用记
      player.currentTrack = track('netease:2')
      offsets.setUserOffsetMs(player.currentTrack, 0)
      expect(mocks.persisted).toEqual([{ command: 'set_lyric_offset', args: { trackKey: 'netease:1', offsetMs: 0 } }])
      offsets.replaceFromSync({ 'netease:1': 300 })
      expect(offsets.getUserOffsetMs(played)).toBe(300)
    })

    it('does not touch the playing track when another track is edited', () => {
      player.currentTrack = track('netease:1')
      const offsets = useLyricOffsetStore()

      offsets.setUserOffsetMs(track('netease:2'), 250)

      expect(player.currentTrack?.syncPayload).toBeUndefined()
      expect(mocks.payloadWrites).toEqual([])
    })

    it('ignores a stale payload delta after the local value was reset on another track', () => {
      const offsets = useLyricOffsetStore()
      const other = track('netease:3', { syncPayload: { userLyricOffsetMs: 700 } })

      offsets.setUserOffsetMs(other, 0)

      expect(offsets.getUserOffsetMs(other)).toBe(0)
      // 同步换上新的载荷值后再采信
      expect(offsets.getUserOffsetMs({ ...other, syncPayload: { userLyricOffsetMs: 800 } })).toBe(800)
    })

    it('saves through the database queue when the backend is available', () => {
      mocks.preloaded = snapshot({})
      const offsets = useLyricOffsetStore()

      offsets.setUserOffsetMs(track('netease:1'), 123.6)
      offsets.clearLocalUserOffset(track('netease:1'))

      expect(mocks.persisted).toEqual([
        { command: 'set_lyric_offset', args: { trackKey: 'netease:1', offsetMs: 124 } },
        { command: 'set_lyric_offset', args: { trackKey: 'netease:1', offsetMs: 0 } },
      ])
      expect(storage.getItem(OFFSETS_KEY)).toBeNull()
    })

    it('replaces the table from sync without writing it back', () => {
      const offsets = useLyricOffsetStore()

      offsets.replaceFromSync({ 'netease:1': 50, 'netease:2': 0 })

      expect(offsets.offsets).toEqual({ 'netease:1': 50, 'netease:2': 0 })
      expect(storage.getItem(OFFSETS_KEY)).toBeNull()
    })

    it('follows a reset on another device although the queued copy still carries the old delta', () => {
      const offsets = useLyricOffsetStore()
      const queued = track('netease:1', { syncPayload: { userLyricOffsetMs: 500 } })
      offsets.setUserOffsetMs(queued, 500, 'kugou')
      expect(offsets.effectiveOffsetMs(queued)).toBe(500)

      offsets.replaceFromSync({ 'netease:1': 0 })
      expect(offsets.getUserOffsetMs(queued)).toBe(0)
      expect(offsets.effectiveOffsetMs(queued)).toBe(1000)

      // 之后在别的设备重新调过，不再按这里上次调整时的酷狗歌词算
      offsets.replaceFromSync({ 'netease:1': 300 })
      expect(offsets.effectiveOffsetMs(queued)).toBe(1300)

      offsets.setUserOffsetMs(queued, 100)
      expect(offsets.getUserOffsetMs(queued)).toBe(100)
    })
  })

  describe('parts of one Bilibili video', () => {
    const VIDEO = 'bilibili:170001'
    /** 同步来的播放历史里，每一集的 id 都是整个视频的 */
    const part = (cid: number, userLyricOffsetMs = 0) =>
      track(VIDEO, { source: 'bilibili', album: `Bilibili|${cid}|BV1xx411c7mD`, syncPayload: { userLyricOffsetMs } })

    it('keeps the offset of one part away from the others', () => {
      const offsets = useLyricOffsetStore()
      player.currentTrack = part(11)
      offsets.setUserOffsetMs(player.currentTrack, 300)
      expect(offsets.getUserOffsetMs(part(22, 500))).toBe(500)
      offsets.setUserOffsetMs(player.currentTrack, 0)

      expect(offsets.getUserOffsetMs(part(11, 300))).toBe(0)
      expect(offsets.getUserOffsetMs(part(22, 500))).toBe(500)
      // 从本地歌单放起来的 id 自己就带着 cid
      expect(offsets.offsets).toEqual({ [`${VIDEO}:11`]: 0 })
      expect(offsets.getUserOffsetMs(track(`${VIDEO}:11`, { album: 'Bilibili|11|BV1xx411c7mD' }))).toBe(0)
    })

    it('reads what an older version kept under the whole video until a part is adjusted', () => {
      storage.setItem(OFFSETS_KEY, JSON.stringify({ [VIDEO]: 200 }))
      storage.setItem(META_KEY, JSON.stringify({ [VIDEO]: { source: 'kugou' } }))
      const offsets = useLyricOffsetStore()
      expect(offsets.effectiveOffsetMs(part(11))).toBe(200)

      offsets.replaceFromSync({ [VIDEO]: 200, [`${VIDEO}:22`]: 100 })
      expect(offsets.getUserOffsetMs(part(11))).toBe(0)

      offsets.replaceFromSync({ [VIDEO]: 200 })
      offsets.setUserOffsetMs(part(11), -50)
      expect(offsets.offsets).toEqual({ [`${VIDEO}:11`]: -50 })
      expect(offsets.getUserOffsetMs(part(22))).toBe(0)
    })
  })

  describe('rebasing when a default changes', () => {
    it('keeps the absolute timing of adjusted tracks from the changed source only', async () => {
      storage.setItem(OFFSETS_KEY, JSON.stringify({ 'netease:1': 200, 'qq:2': 100 }))
      const offsets = useLyricOffsetStore()
      await hydrate()

      settings.cloudMusicOffset = 1500
      await flushPromises()

      expect(offsets.offsets).toEqual({ 'netease:1': -300, 'qq:2': 100 })
      expect(offsets.effectiveOffsetMs(track('netease:1'))).toBe(1200)
      expect(storedOffsets()).toEqual({ 'netease:1': -300, 'qq:2': 100 })
    })

    it('does not rebase while settings are being loaded from disk', async () => {
      storage.setItem(OFFSETS_KEY, JSON.stringify({ 'netease:1': 200 }))
      const offsets = useLyricOffsetStore()

      settings.cloudMusicOffset = 1500
      settings.isHydrated = true
      await flushPromises()

      expect(offsets.offsets).toEqual({ 'netease:1': 200 })

      // 读入完成后的修改以读入值为基线
      settings.cloudMusicOffset = 1600
      await flushPromises()
      expect(offsets.offsets).toEqual({ 'netease:1': 100 })
    })

    it('shows watchers of an adjusted song no change while it is rebased', async () => {
      const store = useLyricOffsetStore()
      await hydrate()
      const [adjusted, plain] = [track('netease:1'), track('netease:2')]
      store.setUserOffsetMs(adjusted, 300, 'netease')
      await flushPromises()
      const seen: number[][] = []
      const stop = watch(
        () => [store.effectiveOffsetMs(adjusted), store.effectiveOffsetMs(plain)],
        value => { seen.push(value) },
      )
      settings.cloudMusicOffset = 1200
      await flushPromises()
      stop()
      expect(seen).toEqual([[1300, 1200]])
    })

    it('replaces the whole table in the database after a rebase', async () => {
      mocks.preloaded = snapshot({ 'netease:1': 200.4 })
      const offsets = useLyricOffsetStore()
      await hydrate()

      settings.cloudMusicOffset = 900
      await flushPromises()

      expect(offsets.offsets).toEqual({ 'netease:1': 300 })
      expect(mocks.persisted).toEqual([{ command: 'rebase_lyric_offsets', args: { changes: { 'netease:1': { from: 200, to: 300 } } } }])
    })

    it('converts from what the database holds after a write failed', async () => {
      mocks.preloaded = snapshot({ 'netease:1': 200, 'netease:2': 50 })
      const offsets = useLyricOffsetStore()
      await hydrate()

      mocks.failing = true
      settings.cloudMusicOffset = 900
      await flushPromises()
      offsets.setUserOffsetMs(track('netease:2'), 70)
      await flushPromises()
      expect(offsets.offsets).toEqual({ 'netease:1': 300, 'netease:2': 70 })

      mocks.failing = false
      settings.cloudMusicOffset = 800
      await flushPromises()
      expect(offsets.offsets).toEqual({ 'netease:1': 400, 'netease:2': 170 })
      expect(mocks.persisted).toEqual([{
        command: 'rebase_lyric_offsets',
        args: { changes: { 'netease:1': { from: 200, to: 400 }, 'netease:2': { from: null, to: 170 } } },
      }])

      settings.cloudMusicOffset = 700
      await flushPromises()
      expect(mocks.persisted[1].args).toEqual({ changes: { 'netease:1': { from: 400, to: 500 }, 'netease:2': { from: 170, to: 270 } } })
    })

    it('follows on from a conversion that is still being written', async () => {
      mocks.preloaded = snapshot({ 'netease:1': 200 })
      useLyricOffsetStore()
      await hydrate()
      settings.cloudMusicOffset = 900
      await Promise.resolve()
      settings.cloudMusicOffset = 800
      await flushPromises()
      const written = mocks.persisted.map(item => (item.args.changes as Record<string, unknown>)['netease:1'])
      expect(written.at(-1)).toMatchObject({ to: 400 })
      expect(written).toEqual(written.length === 1 ? [{ from: 200, to: 400 }] : [{ from: 200, to: 300 }, { from: 300, to: 400 }])
    })

    /** 把写入卡住，逐个放行或者让它失败 */
    function holdWrites() {
      const held: Array<{ command: string; args: Record<string, unknown>; finish: (error?: Error) => Promise<void> }> = []
      mocks.hold = (command, args) => new Promise<void>((resolve, reject) => {
        held.push({ command, args, finish: async (error) => { if (error) reject(error); else resolve(); await flushPromises() } })
      })
      return held
    }

    it.each([false, true])('waits for a manual change before converting it (write fails: %s)', async (fails) => {
      mocks.preloaded = snapshot({ 'netease:1': 200 })
      const offsets = useLyricOffsetStore()
      await hydrate()
      const held = holdWrites()
      offsets.setUserOffsetMs(track('netease:1'), 60)
      offsets.setUserOffsetMs(track('netease:1'), 70)
      settings.cloudMusicOffset = 900
      await flushPromises()
      expect(held.map(write => write.command)).toEqual(['set_lyric_offset', 'set_lyric_offset'])
      await held[0].finish()
      expect(held).toHaveLength(2)
      await held[1].finish(fails ? new Error('disk full') : undefined)
      expect(held[2]).toMatchObject({ command: 'rebase_lyric_offsets', args: { changes: { 'netease:1': { from: fails ? null : 70, to: 170 } } } })
      await held[2].finish()
      expect(held).toHaveLength(3)
    })

    it('does not mistake a manual change for the conversion being written', async () => {
      mocks.preloaded = snapshot({ 'netease:1': 200 })
      const offsets = useLyricOffsetStore()
      await hydrate()
      const held = holdWrites()
      settings.cloudMusicOffset = 900
      await flushPromises()
      // 写到一半又调回原来的数，再改一次默认
      offsets.setUserOffsetMs(track('netease:1'), 200)
      settings.cloudMusicOffset = 800
      await flushPromises()
      await held[1].finish()
      await held[0].finish()
      expect(held[2].args).toEqual({ changes: { 'netease:1': { from: 200, to: 300 } } })
      await held[2].finish()
      expect(held).toHaveLength(3)
    })

    it('tries again when more songs were converted during a failed write', async () => {
      mocks.preloaded = snapshot({ 'netease:1': 200, 'qq:1': 40 })
      useLyricOffsetStore()
      await hydrate()
      const held = holdWrites()
      settings.cloudMusicOffset = 900
      await flushPromises()
      settings.qqMusicOffset = 400
      await flushPromises()
      expect(held).toHaveLength(1)
      await held[0].finish(new Error('disk full'))
      expect(held[1].args).toEqual({ changes: { 'netease:1': { from: 200, to: 300 }, 'qq:1': { from: 40, to: 140 } } })
      await held[1].finish(new Error('disk full'))
      expect(held).toHaveLength(2)
    })

    describe('when a write failed', () => {
      beforeEach(() => { vi.useFakeTimers() })
      afterEach(() => { vi.useRealTimers() })
      const forced = (to: number) => [{ command: 'rebase_lyric_offsets', args: { changes: { 'netease:1': { from: null, to } } } }]

      it('tries again on its own, less and less often', async () => {
        mocks.preloaded = snapshot({ 'netease:1': 200 })
        const offsets = useLyricOffsetStore()
        await hydrate()
        mocks.failing = true
        offsets.setUserOffsetMs(track('netease:1'), 70)
        await vi.advanceTimersByTimeAsync(3_000)
        mocks.failing = false
        await vi.advanceTimersByTimeAsync(2_000)
        expect(mocks.persisted).toEqual([])
        await vi.advanceTimersByTimeAsync(2_000)
        expect(mocks.persisted).toEqual(forced(70))
        await vi.advanceTimersByTimeAsync(120_000)
        expect(mocks.persisted).toHaveLength(1)
      })

      it('writes the playlists again when only they were not saved', async () => {
        mocks.preloaded = snapshot({ 'netease:1': 200 })
        const playing = track('netease:1', { syncPayload: { userLyricOffsetMs: 200 } })
        player.currentTrack = playing
        const offsets = useLyricOffsetStore()
        await hydrate()
        mocks.payloadFailing = true
        offsets.setUserOffsetMs(playing, 70)
        await vi.advanceTimersByTimeAsync(3_000)
        expect(mocks.persisted.slice(1)).toEqual(forced(70))
      })

      it('keeps what is not saved yet when a sync returns other songs', async () => {
        mocks.preloaded = snapshot({ 'netease:1': 200, 'netease:2': 50 })
        const offsets = useLyricOffsetStore()
        await hydrate()
        mocks.failing = true
        offsets.setUserOffsetMs(track('netease:1'), 70)
        await vi.advanceTimersByTimeAsync(0)
        mocks.failing = false
        offsets.replaceFromSync({ 'netease:1': 200, 'netease:2': 90 })
        expect(offsets.offsets).toEqual({ 'netease:1': 70, 'netease:2': 90 })
        await vi.advanceTimersByTimeAsync(3_000)
        expect(mocks.persisted).toEqual(forced(70))
      })
    })

    it('writes a delta that became zero later when the first write failed', async () => {
      mocks.preloaded = snapshot({ 'netease:1': 200 })
      useLyricOffsetStore()
      await hydrate()
      mocks.failing = true
      settings.cloudMusicOffset = 1200
      await flushPromises()
      mocks.failing = false
      settings.cloudMusicOffset = 1300
      await flushPromises()
      expect(mocks.persisted).toEqual([{ command: 'rebase_lyric_offsets', args: { changes: { 'netease:1': { from: 200, to: 0 } } } }])
    })

    it('keeps a reset from another device when a default changes', async () => {
      mocks.preloaded = snapshot({ 'netease:1': 200, 'netease:2': 0 })
      const offsets = useLyricOffsetStore()
      await hydrate()

      settings.cloudMusicOffset = 900
      await flushPromises()

      expect(offsets.offsets).toEqual({ 'netease:1': 300, 'netease:2': 0 })
      expect(mocks.persisted).toEqual([{ command: 'rebase_lyric_offsets', args: { changes: { 'netease:1': { from: 200, to: 300 } } } }])
    })

    it('keeps a delta that became zero on record, so old copies cannot bring it back', async () => {
      mocks.preloaded = snapshot({ 'netease:5': 500, 'qq:1': 40 })
      const synced = track('netease:5', { syncPayload: { userLyricOffsetMs: 500 } })
      const offsets = useLyricOffsetStore()
      await hydrate()

      settings.cloudMusicOffset = 1500
      await flushPromises()

      expect(offsets.offsets).toEqual({ 'netease:5': 0, 'qq:1': 40 })
      // 只送这次换算的，别的歌可能刚被同步改过
      expect(mocks.persisted).toEqual([{ command: 'rebase_lyric_offsets', args: { changes: { 'netease:5': { from: 500, to: 0 } } } }])
      expect(offsets.getUserOffsetMs(synced)).toBe(0)
      expect(offsets.effectiveOffsetMs(synced)).toBe(1500)
      offsets.replaceFromSync({ 'netease:5': 300 })
      expect(offsets.getUserOffsetMs(synced)).toBe(300)
    })
  })

  describe('shouldResetOffsetForMatch', () => {
    it('resets only adjusted tracks whose calibration belongs to another source', () => {
      const offsets = useLyricOffsetStore()
      const adjusted = track('netease:1')
      offsets.setUserOffsetMs(adjusted, 200, 'netease')

      expect(offsets.shouldResetOffsetForMatch(track('netease:2'), 'qq')).toBe(false)
      expect(offsets.shouldResetOffsetForMatch(adjusted, 'netease')).toBe(false)
      expect(offsets.shouldResetOffsetForMatch(adjusted, 'qq')).toBe(true)
    })

    it('resets when the displayed lyrics already came from another source', () => {
      const offsets = useLyricOffsetStore()
      const adjusted = track('netease:1', { syncPayload: { matchedLyricSource: 'kugou' } })
      offsets.setUserOffsetMs(adjusted, 200, null)

      expect(offsets.shouldResetOffsetForMatch(adjusted, 'netease')).toBe(true)
      expect(offsets.shouldResetOffsetForMatch(adjusted, 'kugou')).toBe(false)
    })

    it('treats lyrics without a default offset as their own source', () => {
      const offsets = useLyricOffsetStore()
      const youtube = track('youtube:abc', { syncPayload: { matchedLyricSource: 'YOUTUBE' } })
      offsets.setUserOffsetMs(youtube, 200, null)
      const netease = track('netease:1')
      offsets.setUserOffsetMs(netease, 200, 'netease')

      expect(offsets.shouldResetOffsetForMatch(youtube, 'none')).toBe(false)
      expect(offsets.shouldResetOffsetForMatch(youtube, 'kugou')).toBe(true)
      expect(offsets.shouldResetOffsetForMatch(netease, 'none')).toBe(true)
    })
  })
})
