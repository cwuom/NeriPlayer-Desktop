import { beforeEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.fn()
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

const { loadAudioOutputFormat } = await import('@/modules/playback/playbackAudioInfo')

describe('loadAudioOutputFormat', () => {
  beforeEach(() => invoke.mockReset())

  it('returns the format the output stream actually runs at', async () => {
    const format = { exclusiveRequested: true, exclusive: true, sampleRateHz: 44_100, channels: 2, bitDepth: 24, float: false }
    invoke.mockResolvedValue(format)

    await expect(loadAudioOutputFormat()).resolves.toEqual(format)
    expect(invoke).toHaveBeenCalledWith('get_audio_output_format')
  })

  it('treats a missing session as no format', async () => {
    invoke.mockResolvedValue(null)
    await expect(loadAudioOutputFormat()).resolves.toBeNull()
  })

  it('drops payloads without a usable sample rate', async () => {
    for (const raw of ['44100', { exclusive: true }, { sampleRateHz: 0 }, { sampleRateHz: 44_100.5 }]) {
      invoke.mockResolvedValue(raw)
      await expect(loadAudioOutputFormat()).resolves.toBeNull()
    }
  })
})
