import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, reactive, toRefs } from 'vue'
import type { SettingsIpc } from '@/components/settings/settingsShared'
import type { AudioOutputFormat } from '@/modules/playback/playbackAudioInfo'

const state = reactive({
  audioOutputDevice: 'Speakers (USB DAC)',
  audioExclusiveMode: false,
  volumeBalance: 0,
  neteaseQuality: 'exhigh',
  youtubeQuality: 'high',
  biliQuality: 'high',
  youtubePlaybackSource: 'auto',
})
const toastError = vi.fn()

vi.mock('pinia', () => ({ storeToRefs: () => toRefs(state) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/settings', () => ({ YOUTUBE_PLAYBACK_SOURCES: ['auto'], useSettingsStore: () => state }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({}) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: toastError }) }))
vi.mock('@/modules/shortcuts/platform', () => ({ isWindowsPlatform: true }))

const { audioOutputFormatStatus, usePlaybackSettings } = await import('@/components/settings/usePlaybackSettings')

function ipcWith(
  setAudioExclusiveMode: SettingsIpc['setAudioExclusiveMode'],
  getAudioOutputFormat: SettingsIpc['getAudioOutputFormat'] = async () => null,
  onAudioOutputFormatChanged: SettingsIpc['onAudioOutputFormatChanged'] = async () => () => {},
) {
  return { setAudioExclusiveMode, getAudioOutputFormat, onAudioOutputFormatChanged, listAudioOutputDevices: async () => [] } as unknown as SettingsIpc
}

function outputFormat(overrides: Partial<AudioOutputFormat> = {}): AudioOutputFormat {
  return { exclusiveRequested: true, exclusive: true, sampleRateHz: 44_100, channels: 2, bitDepth: 32, float: false, ...overrides }
}

const interpolate = (key: string, named?: Record<string, unknown>) => named ? `${key}${JSON.stringify(named)}` : key

describe('WASAPI exclusive output toggle', () => {
  beforeEach(() => {
    state.audioExclusiveMode = false
    toastError.mockReset()
  })

  it('is offered on Windows and sends the selected device so the backend rebuilds that output', async () => {
    const setExclusive = vi.fn(async () => undefined)
    const settings = usePlaybackSettings(ipcWith(setExclusive))
    expect(settings.exclusiveOutputAvailable).toBe(true)

    await settings.changeAudioExclusiveMode(true)

    expect(setExclusive).toHaveBeenCalledWith(true, 'Speakers (USB DAC)')
    expect(state.audioExclusiveMode).toBe(true)
    expect(settings.audioOutputSwitching.value).toBe(false)
  })

  it('keeps the saved value and reports the failure when the backend refuses', async () => {
    const settings = usePlaybackSettings(ipcWith(vi.fn(async () => { throw new Error('device busy') })))

    await settings.changeAudioExclusiveMode(true)

    expect(state.audioExclusiveMode).toBe(false)
    expect(toastError).toHaveBeenCalledWith('settings.audio_exclusive_failed')
    expect(settings.audioOutputSwitching.value).toBe(false)
  })

  it('explains that exclusive output has to wait until the LAN room is left', async () => {
    const settings = usePlaybackSettings(ipcWith(vi.fn(async () => { throw 'LAN_ACTIVE' })))

    await settings.changeAudioExclusiveMode(true)

    expect(state.audioExclusiveMode).toBe(false)
    expect(toastError).toHaveBeenCalledWith('lan.errors.OUTPUT')
  })

  it('ignores repeated clicks while a rebuild is in flight and no-op toggles', async () => {
    let finish: () => void = () => {}
    const setExclusive = vi.fn(() => new Promise<void>((resolve) => { finish = resolve }))
    const settings = usePlaybackSettings(ipcWith(setExclusive))

    const first = settings.changeAudioExclusiveMode(true)
    await settings.changeAudioExclusiveMode(true)
    await settings.changeAudioExclusiveMode(false)
    finish()
    await first
    await settings.changeAudioExclusiveMode(true)

    expect(setExclusive).toHaveBeenCalledTimes(1)
    expect(state.audioExclusiveMode).toBe(true)
  })
})

describe('exclusive output format status (#96)', () => {
  beforeEach(() => {
    state.audioExclusiveMode = false
  })

  it('shows the sample rate the device actually runs at, so users can see it follow the track', () => {
    expect(audioOutputFormatStatus(outputFormat(), interpolate))
      .toBe('settings.audio_exclusive_status_active{"rate":"44.1 kHz","bits":"settings.audio_exclusive_bits{\\"bits\\":32}"}')
    expect(audioOutputFormatStatus(outputFormat({ sampleRateHz: 96_000, bitDepth: 24 }), interpolate))
      .toContain('"rate":"96 kHz"')
    expect(audioOutputFormatStatus(outputFormat({ float: true }), interpolate))
      .toContain('settings.audio_exclusive_bits_float')
  })

  it('says so when exclusive was requested but playback fell back to the shared mixer', () => {
    expect(audioOutputFormatStatus(outputFormat({ exclusive: false, sampleRateHz: 48_000 }), interpolate))
      .toBe('settings.audio_exclusive_status_fallback{"rate":"48 kHz"}')
  })

  it('stays empty without a session or when exclusive output was not requested', () => {
    expect(audioOutputFormatStatus(null, interpolate)).toBe('')
    expect(audioOutputFormatStatus(outputFormat({ exclusiveRequested: false, exclusive: false }), interpolate)).toBe('')
  })

  it('reloads the output format after the toggle rebuilds the stream', async () => {
    const formats = [null, outputFormat({ sampleRateHz: 88_200 })]
    const getFormat = vi.fn(async () => formats.shift() ?? null)
    const settings = usePlaybackSettings(ipcWith(vi.fn(async () => undefined), getFormat))
    await vi.waitFor(() => expect(getFormat).toHaveBeenCalledTimes(1))
    expect(settings.audioOutputFormatText.value).toBe('')

    await settings.changeAudioExclusiveMode(true)

    await vi.waitFor(() => expect(getFormat).toHaveBeenCalledTimes(2))
    await vi.waitFor(() => expect(settings.audioOutputFormatText.value).toBe('settings.audio_exclusive_status_active'))
    expect(settings.audioOutputFormatFallback.value).toBe(false)
  })

  it('follows output rebuilds the backend reports, such as a removed DAC falling back to shared mode', async () => {
    let push: (format: AudioOutputFormat | null) => void = () => {}
    const unlisten = vi.fn()
    const subscribe = vi.fn(async (handler: (format: AudioOutputFormat | null) => void) => {
      push = handler
      return unlisten
    })
    state.audioExclusiveMode = true
    const scope = effectScope()
    const settings = scope.run(() => usePlaybackSettings(ipcWith(vi.fn(async () => undefined), async () => null, subscribe)))!
    await vi.waitFor(() => expect(subscribe).toHaveBeenCalledTimes(1))

    push(outputFormat({ sampleRateHz: 96_000 }))
    expect(settings.audioOutputFormatText.value).toBe('settings.audio_exclusive_status_active')
    push(outputFormat({ exclusive: false, sampleRateHz: 48_000 }))
    expect(settings.audioOutputFormatText.value).toBe('settings.audio_exclusive_status_fallback')
    expect(settings.audioOutputFormatFallback.value).toBe(true)
    push(null)
    expect(settings.audioOutputFormatText.value).toBe('')

    scope.stop()
    expect(unlisten).toHaveBeenCalledTimes(1)
  })

  it('drops a subscription that resolves after the settings page is gone', async () => {
    let resolve: (stop: () => void) => void = () => {}
    const unlisten = vi.fn()
    const scope = effectScope()
    scope.run(() => usePlaybackSettings(ipcWith(vi.fn(async () => undefined), async () => null,
      () => new Promise<() => void>((accept) => { resolve = accept }))))
    scope.stop()

    resolve(unlisten)

    await vi.waitFor(() => expect(unlisten).toHaveBeenCalledTimes(1))
  })

  it('keeps the last known format when the backend cannot be reached', async () => {
    const getFormat = vi.fn()
      .mockResolvedValueOnce(outputFormat({ exclusive: false, sampleRateHz: 48_000 }))
      .mockRejectedValue(new Error('ipc down'))
    const settings = usePlaybackSettings(ipcWith(vi.fn(async () => undefined), getFormat))
    await vi.waitFor(() => expect(getFormat).toHaveBeenCalledTimes(1))

    await settings.changeAudioExclusiveMode(true)

    await vi.waitFor(() => expect(getFormat).toHaveBeenCalledTimes(2))
    expect(settings.audioOutputFormatText.value).toBe('settings.audio_exclusive_status_fallback')
    expect(settings.audioOutputFormatFallback.value).toBe(true)
  })
})
