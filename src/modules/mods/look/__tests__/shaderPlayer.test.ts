import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { translateShader } from '../agsl/translate'
import type { CoverPicture } from '../coverPicture'
import { ShaderPainter } from '../glProgram'
import { liveSound } from '../liveSound'
import { BANDS, POINTS } from '../sound'
import { ShaderPlayer, type ShaderPlayerOptions } from '../shaderPlayer'
import { fakeGl } from './fakeGl'

const frames = vi.hoisted(() => ({ waiting: new Map<number, (nowMs: number) => void>(), next: 1 }))
vi.mock('../liveSound', () => ({ liveSound: { read: vi.fn(() => null) } }))
vi.mock('@/utils/frameLoop', () => ({
  LOW_PERFORMANCE_INTERVAL_MS: 1000 / 30,
  scheduleFrame: (callback: (nowMs: number) => void) => {
    frames.waiting.set(frames.next, callback)
    return frames.next++
  },
  cancelFrame: (handle: number) => { frames.waiting.delete(handle) },
}))

const SHADER = `uniform float2 resolution; uniform float time; uniform float level; uniform float amount; uniform float spectrumLive;
uniform shader spectrum; uniform shader waveform; uniform shader image;
half4 main(float2 p) { return image.eval(p) + (spectrum.eval(p) + waveform.eval(p)) * amount * level * time * spectrumLive; }`

let now = 0
function run(ms: number, gapMs = 1000 / 60): number {
  let count = 0
  for (const end = now + ms; now < end && frames.waiting.size; count++) {
    now += gapMs
    const due = [...frames.waiting.values()]
    frames.waiting.clear()
    due.forEach(callback => callback(now))
  }
  return count
}

describe('shader painter', () => {
  it('says what the driver did not like', () => {
    const shader = translateShader(SHADER)
    expect(() => new ShaderPainter(fakeGl({ compiles: false }).gl, shader)).toThrow('ERROR: 0:7: syntax')
    expect(() => new ShaderPainter(fakeGl({ links: false }).gl, shader)).toThrow('could not be linked')
  })
})

describe('shader player', () => {
  const scene = { playing: true, audioReactive: true, soundRevision: 1, level: 0.5, beat: 0.1, accent: [1, 1, 1] }
  let page: ReturnType<typeof fakeGl>
  const drawn = vi.fn()
  const smooth = vi.fn()
  const slow = vi.fn()

  function play(over: Partial<ShaderPlayerOptions> = {}, source = SHADER): ShaderPlayer {
    page = fakeGl()
    const player = new ShaderPlayer(page.gl, translateShader(source), {
      pixels: 500, patience: 1, isLowPerformance: false, isStill: false, cover: null,
      scene: () => scene, onDrawn: drawn, onSmooth: smooth, onTooSlow: slow, ...over,
    })
    player.resize(2000, 1000)
    return player
  }

  beforeEach(() => {
    now = 1000
    frames.waiting.clear()
    Object.assign(scene, { playing: true, audioReactive: true, soundRevision: 1, level: 0.5, beat: 0.1 })
    for (const listener of [drawn, smooth, slow]) listener.mockClear()
  })
  afterEach(() => vi.clearAllMocks())

  it('draws a smaller picture and moves its uniforms', () => {
    play().give({ amount: 0.7, unknown: 1, spectrumLive: 0 })
    run(1000)
    expect(page.draws.at(-1)).toEqual([1000, 500])
    expect(page.uniforms).toMatchObject({ neri_size: [1000, 500], m_resolution: [1000, 500], m_amount: [0.7], m_spectrumLive: [1] })
    expect(page.uniforms.m_time[0]).toBeGreaterThan(0.9)
    expect(page.uniforms.m_level[0]).toBeCloseTo(0.5, 1)
    expect(page.uploads).toContain(64)
  })

  it('uploads PCM strips to the GPU and neutralizes them when reactive visuals are disabled', () => {
    const bands = new Uint8Array(BANDS)
    const waveform = new Uint8Array(POINTS).fill(128)
    bands[BANDS - 1] = 189
    waveform[0] = 23
    const read = vi.mocked(liveSound.read)
    read.mockReturnValue({ generation: 1, bands, waveform })
    try {
      const player = play()
      run(50)
      expect(page.stripPixels[BANDS].slice(-4)).toEqual(new Uint8Array([189, 189, 0, 255]))
      expect(page.stripPixels[POINTS].slice(0, 4)).toEqual(new Uint8Array([23, 0, 0, 255]))
      expect(read).toHaveBeenCalled()
      // Device recreation can happen without changing the front-end playback command.
      bands[BANDS - 1] = 7
      read.mockReturnValue({ generation: 2, bands, waveform })
      run(50)
      expect(page.stripPixels[BANDS].slice(-4)).toEqual(new Uint8Array([7, 7, 0, 255]))
      read.mockClear()
      scene.audioReactive = false
      run(100)
      expect(page.stripPixels[BANDS].slice(-4)).toEqual(new Uint8Array([0, 0, 0, 255]))
      expect(page.stripPixels[POINTS].slice(0, 4)).toEqual(new Uint8Array([128, 0, 0, 255]))
      expect(read).not.toHaveBeenCalled()
      scene.audioReactive = true
      player.setAwake(false)
      run(100)
      expect(read).not.toHaveBeenCalled()
    } finally {
      read.mockReturnValue(null)
    }
  })

  it('does not acquire live PCM for shaders without audio textures', () => {
    play({}, 'uniform float2 resolution; half4 main(float2 p) { return half4(p.x / resolution.x); }')
    run(100)
    expect(page.draws.length).toBeGreaterThan(0)
    expect(liveSound.read).not.toHaveBeenCalled()
    expect(page.uploads).not.toContain(BANDS)
    expect(page.uploads).not.toContain(POINTS)
  })

  it('resets held peaks after seek even if the output generation is unchanged', () => {
    const bands = new Uint8Array(BANDS).fill(189)
    const waveform = new Uint8Array(POINTS).fill(128)
    const read = vi.mocked(liveSound.read)
    read.mockReturnValue({ generation: 1, bands, waveform })
    try {
      play()
      run(50)
      expect(page.stripPixels[BANDS].slice(0, 4)).toEqual(new Uint8Array([189, 189, 0, 255]))
      bands.fill(7)
      run(50)
      expect(page.stripPixels[BANDS][1]).toBeGreaterThan(7)
      scene.soundRevision++
      run(50)
      expect(read).toHaveBeenLastCalledWith(scene.soundRevision)
      expect(page.stripPixels[BANDS].slice(0, 4)).toEqual(new Uint8Array([7, 7, 0, 255]))
    } finally {
      read.mockReturnValue(null)
    }
  })

  it('draws at most 60 times a second', () => {
    play()
    run(1000, 1000 / 144)
    expect(drawn.mock.calls.length).toBeGreaterThan(55)
    expect(drawn.mock.calls.length).toBeLessThan(65)
  })

  it('passes its trial, then stops soon after the music and wakes up again', () => {
    const player = play()
    run(1600)
    expect(smooth).toHaveBeenCalled()
    scene.playing = false
    run(20_000)
    expect(frames.waiting.size).toBe(0)
    drawn.mockClear()
    player.give(null)
    run(1000)
    expect(drawn).toHaveBeenCalledTimes(1)
  })

  it('rests while it cannot be seen', () => {
    const player = play()
    player.setAwake(false)
    expect(frames.waiting.size).toBe(0)
    player.give(null)
    expect(frames.waiting.size).toBe(0)
    player.setAwake(true)
    expect(run(100)).toBeGreaterThan(3)
  })

  it('gets coarser, then slower, and gives up in the end', () => {
    play()
    run(2000, 35)
    expect(page.draws.at(-1)).toEqual([600, 300])
    drawn.mockClear()
    run(6000, 60)
    expect(slow).toHaveBeenCalledTimes(1)
    expect(frames.waiting.size).toBe(0)
  })

  it('draws half the size in low performance mode', () => {
    play({ isLowPerformance: true })
    run(4000, 1000 / 30)
    expect(page.draws.at(-1)).toEqual([500, 250])
    expect(slow).not.toHaveBeenCalled()
  })

  it('draws a single picture when animations are off', () => {
    play({ isStill: true })
    run(1000)
    expect(drawn).toHaveBeenCalledTimes(1)
    expect(smooth).toHaveBeenCalledTimes(1)
    expect(page.uniforms.m_time).toEqual([8])
  })

  it('hands over the cover when it changes and again after the driver was reset', () => {
    const picture = {} as HTMLCanvasElement
    let isNew = true
    const cover = { isFading: false, advance: () => (isNew ? picture : null), again: () => { isNew = true } }
    const player = play({ cover: cover as unknown as CoverPicture })
    run(10)
    isNew = false
    const count = () => page.uploads.filter(width => width === -1).length
    expect(count()).toBe(1)
    run(200)
    expect(count()).toBe(1)
    player.restore()
    run(10)
    expect(count()).toBe(2)
  })
})
