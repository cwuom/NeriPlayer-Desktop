// @vitest-environment happy-dom
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { useUndoActions } from '@/composables/player/useUndoActions'
import { USER_PRESET_LIMIT } from '@/modules/audioEffects/model'
import { LEGACY_PLAYER_STATE_KEY } from '@/modules/persistence/userData'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn(async (..._args: unknown[]): Promise<unknown> => null))
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true, convertFileSrc: (path: string) => path }))
vi.mock('@tauri-apps/api/event', () => ({ emit: async () => {}, listen: async () => () => {} }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key, locale: { value: 'en' } } } }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const track = (id: string): TrackInfo =>
  ({ id: `netease:${id}`, title: id, artist: 'artist', album: '', durationMs: 1000, coverUrl: '', audioUrl: '' })

/** 点最后一条提示上的撤销 */
async function undo(text: string) {
  const message = useToastStore().messages.at(-1)!
  expect(message).toMatchObject({ text, action: { label: 'common.undo' } })
  await message.action!.handler()
  await nextTick()
}

describe('undo', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    vi.stubGlobal('localStorage', new MemoryStorage())
    invoke.mockClear()
    setActivePinia(createPinia())
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  it('brings a cleared queue back, with the songs heartbeat mode added', async () => {
    const heartbeat = { enabled: true, insertedKeys: ['netease:c'] }
    localStorage.setItem('neri:heartbeat-state', JSON.stringify(heartbeat))
    localStorage.setItem(LEGACY_PLAYER_STATE_KEY, JSON.stringify({ queue: ['a', 'b', 'c'].map(track), queueIndex: 1 }))
    useSettingsStore().keepPlaybackMode = true
    const player = usePlayerStore()
    useUndoActions().clearQueue()
    expect([player.queue.length, player.queueIndex, player.currentTrack?.title]).toEqual([0, -1, 'b'])
    await undo('player.queue_cleared')
    expect(player.queue.map(item => item.title)).toEqual(['a', 'b', 'c'])
    expect(player.queueIndex).toBe(1)
    expect(player.queue.map(item => player.isHeartbeatInserted(item))).toEqual([false, false, true])
    expect(JSON.parse(localStorage.getItem('neri:heartbeat-state')!)).toEqual(heartbeat)
  })

  it('puts a deleted preset back in its place and selects it again', async () => {
    const player = usePlayerStore()
    const ids = ['one', 'two', 'three'].map(name => player.saveAudioEffectsPreset(name))
    player.setAudioEffectsPreset(ids[1])
    useUndoActions().deletePreset(ids[1])
    expect(player.audioEffects.userPresets.map(preset => preset.name)).toEqual(['one', 'three'])
    await undo('dsp.preset_deleted')
    expect(player.audioEffects.userPresets.map(preset => preset.name)).toEqual(['one', 'two', 'three'])
    expect(player.audioEffectsProfile.presetId).toBe(ids[1])
  })

  it('keeps the preset saved into the free place when the list is full again', async () => {
    const player = usePlayerStore()
    const ids = Array.from({ length: USER_PRESET_LIMIT }, (_, index) => player.saveAudioEffectsPreset(`preset ${index}`))
    useUndoActions().deletePreset(ids[3])
    player.saveAudioEffectsPreset('new')
    await undo('dsp.preset_deleted')
    const names = player.audioEffects.userPresets.map(preset => preset.name)
    expect([names.length, names.at(-1), names.includes('preset 3')]).toEqual([USER_PRESET_LIMIT, 'new', false])

    await vi.advanceTimersByTimeAsync(30_000)
    player.deleteAudioEffectsPreset(ids[5])
    await undo('dsp.preset_deleted · dsp.preset_limit')
    expect(player.audioEffects.userPresets[3].name).toBe('preset 3')
  })

  it('does not bring the heartbeat marks back when another list plays by then', async () => {
    localStorage.setItem('neri:heartbeat-state', JSON.stringify({ enabled: true, insertedKeys: ['netease:c'] }))
    localStorage.setItem(LEGACY_PLAYER_STATE_KEY, JSON.stringify({ queue: ['a', 'b', 'c'].map(track), queueIndex: 1 }))
    useSettingsStore().keepPlaybackMode = true
    const player = usePlayerStore()
    useUndoActions().clearQueue()
    player.playAll(['x', 'c'].map(track))
    await undo('player.queue_cleared')
    expect(player.queue.map(item => [item.title, player.isHeartbeatInserted(item)])).toEqual([['x', false], ['c', false]])
  })

  it('does not touch the sound that was changed after the preset was deleted', async () => {
    const player = usePlayerStore()
    const id = player.saveAudioEffectsPreset('one')
    useUndoActions().deletePreset(id)
    player.updateAudioEffectsSound({ bassDb: 5 })
    await undo('dsp.preset_deleted')
    expect(player.audioEffects.userPresets).toHaveLength(1)
    expect(player.audioEffectsProfile).toMatchObject({ presetId: 'custom', sound: { bassDb: 5 } })
  })

  it('brings every reset effect back to the player and the audio engine', async () => {
    const player = usePlayerStore()
    const settings = useSettingsStore()
    player.updateAudioEffectsProfile({ enabled: true, sound: { ...player.audioEffectsProfile.sound, bassDb: 5 } })
    await player.setSpeed(1.25)
    await player.setPitch(1.5)
    await player.setLoudnessGain(300)
    await player.setVinylEffect(true)
    await vi.advanceTimersByTimeAsync(500)

    useUndoActions().resetEffects()
    player.saveAudioEffectsPreset('new')
    await vi.advanceTimersByTimeAsync(500)
    expect([player.playbackSpeed, player.playbackPitch, player.loudnessGainMb, player.vinylEffectEnabled]).toEqual([1, 1, 0, false])
    expect(player.audioEffectsProfile.enabled).toBe(false)

    invoke.mockClear()
    await undo('player.effects_reset')
    await vi.advanceTimersByTimeAsync(500)
    expect([player.playbackSpeed, player.playbackPitch, player.loudnessGainMb, player.vinylEffectEnabled]).toEqual([1.25, 1.5, 300, true])
    expect(player.audioEffectsProfile).toMatchObject({ enabled: true, sound: { bassDb: 5 } })
    expect(settings.audioEffects.userPresets.map(preset => preset.name)).toEqual(['new'])
    expect(invoke).toHaveBeenCalledWith('set_speed', { speed: 1.25 })
    expect(invoke).toHaveBeenCalledWith('set_pitch', { pitch: 1.5 })
    expect(invoke).toHaveBeenCalledWith('set_loudness_gain', { gainMb: 300 })
    expect(invoke).toHaveBeenCalledWith('set_vinyl_effect', { enabled: true })
    expect(invoke).toHaveBeenCalledWith('set_audio_effects', expect.objectContaining({
      settings: expect.objectContaining({ main: expect.objectContaining({ enabled: true }) }),
    }))
  })
})
