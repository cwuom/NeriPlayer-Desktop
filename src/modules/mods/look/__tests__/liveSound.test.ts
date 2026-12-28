import { describe, expect, it, vi } from 'vitest'
import { decodeSoundFrame, LiveSoundFeed } from '../liveSound'
import { BANDS, POINTS } from '../sound'

const payload = (band: number, generation = 1) => ({ generation, bands: Array<number>(BANDS).fill(band), waveform: Array<number>(POINTS).fill(128) })
const finish = async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve() }

describe('live sound feed', () => {
  it('validates exact strip sizes and byte ranges', () => {
    expect(decodeSoundFrame(payload(42))?.bands).toEqual(new Uint8Array(BANDS).fill(42))
    for (const frame of [undefined, null, {}, { ...payload(42), bands: [42] }, payload(-1), payload(256), payload(0.2), payload(NaN), payload(42, -1), payload(42, 0.5), { ...payload(42), generation: undefined }]) {
      expect(decodeSoundFrame(frame)).toBeNull()
    }
  })

  it('shares one bounded request between all drawing shaders', async () => {
    let now = 0
    let complete: (value: unknown) => void = () => {}
    const request = vi.fn(() => new Promise<unknown>(resolve => { complete = resolve }))
    const feed = new LiveSoundFeed(request, () => now)
    expect(feed.read(1)).toBeNull()
    expect(feed.read(1)).toBeNull()
    now = 50
    feed.read(1)
    expect(request).toHaveBeenCalledTimes(1)
    complete(payload(84))
    await finish()
    expect(feed.read(1)?.bands[0]).toBe(84)
    expect(feed.read(1)?.bands[0]).toBe(84)
    expect(request).toHaveBeenCalledTimes(2)
    complete(payload(60))
    await finish()
    now = 75
    expect(feed.read(1)?.bands[0]).toBe(60)
    expect(request).toHaveBeenCalledTimes(2)
  })

  it('does not carry old frames over a seek or a long gap in drawing', async () => {
    let now = 0
    let complete: (value: unknown) => void = () => {}
    const request = vi.fn(() => new Promise<unknown>(resolve => { complete = resolve }))
    const feed = new LiveSoundFeed(request, () => now)
    feed.read(1)
    complete(payload(84))
    await finish()
    now = 40
    expect(feed.read(1)?.bands[0]).toBe(84)
    expect(feed.read(2)).toBeNull()
    complete(payload(90)) // request from before the seek
    await finish()
    expect(feed.read(2)).toBeNull()
    complete(payload(25))
    await finish()
    expect(feed.read(2)?.bands[0]).toBe(25)
    now = 310
    expect(feed.read(2)).toBeNull()
  })

  it('invalidates on native output recreation even without a frontend command, including delayed older responses', async () => {
    let now = 0
    let complete: (value: unknown) => void = () => {}
    const request = vi.fn(() => new Promise<unknown>(resolve => { complete = resolve }))
    const feed = new LiveSoundFeed(request, () => now)
    feed.read(1)
    complete(payload(84, 10))
    await finish()
    now = 34
    expect(feed.read(1)?.bands[0]).toBe(84)
    feed.observeGeneration(11)
    expect(feed.read(1)).toBeNull()
    complete(payload(90, 10))
    await finish()
    expect(feed.read(1)).toBeNull()
    complete(payload(45, 10)) // a response started after notification, but reporting an older session
    await finish()
    now = 68
    expect(feed.read(1)).toBeNull()
    complete({ generation: 12, bands: null, waveform: null })
    await finish()
    now = 102
    expect(feed.read(1)).toBeNull()
    complete(payload(78, 12))
    await finish()
    feed.observeGeneration(11) // delayed status event
    expect(feed.read(1)?.bands[0]).toBe(78)
    feed.observeGeneration(null) // output removed
    expect(feed.read(1)).toBeNull()
  })

  it('clears refused or stale responses instead of inventing a signal', async () => {
    let now = 0
    const request = vi.fn<() => Promise<unknown>>()
      .mockResolvedValueOnce(payload(84))
      .mockRejectedValueOnce(new Error('unavailable'))
      .mockImplementation(() => new Promise(() => {}))
    const feed = new LiveSoundFeed(request, () => now)
    feed.read(1)
    await finish()
    now = 34
    expect(feed.read(1)?.bands[0]).toBe(84)
    await finish()
    now = 68
    expect(feed.read(1)).toBeNull()
    now = 400
    expect(feed.read(1)).toBeNull()
    expect(request).toHaveBeenCalledTimes(3)
  })
})
