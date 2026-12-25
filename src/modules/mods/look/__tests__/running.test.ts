import { describe, expect, it } from 'vitest'
import { ModFrameGuard } from '../frameGuard'
import { EffectLedger } from '../ledger'
import { SoundStrips } from '../sound'
import { momentValues, ShaderClock, uniformValues } from '../uniforms'

function memory(saved: Record<string, string> = {}, isFull = false) {
  return {
    getItem: (key: string) => saved[key] ?? null,
    setItem: (key: string, value: string) => { if (isFull) throw new Error('full'); saved[key] = value },
    removeItem: (key: string) => { delete saved[key] },
  }
}

describe('frame guard', () => {
  const watch = (guard: ModFrameGuard, gapMs: number, seconds: number) => {
    const verdicts = new Set<string>()
    for (let now = 1000; now < 1000 + seconds * 1000; now += gapMs) verdicts.add(guard.onFrame(now))
    return verdicts
  }

  it('is happy with 60 frames and only slows down at 30', () => {
    expect(watch(new ModFrameGuard(1), 16.7, 10)).toEqual(new Set(['running', 'smooth']))
    expect(watch(new ModFrameGuard(1), 33.3, 10)).toEqual(new Set(['running', 'slow']))
  })

  it('stops what stays slower than a film, the less important the sooner', () => {
    const until = (patience: number) => {
      const guard = new ModFrameGuard(patience)
      let now = 1000
      while (guard.onFrame(now) !== 'stop') now += 60
      return now
    }
    expect(until(1)).toBeLessThan(until(4))
  })

  it('expects 30 frames when the app itself limits them, and does not count a pause', () => {
    expect(watch(new ModFrameGuard(1, 1000 / 30), 33.3, 10)).toEqual(new Set(['running', 'smooth']))
    const guard = new ModFrameGuard(0)
    guard.onFrame(1000)
    guard.rest()
    expect(guard.onFrame(9_000_000)).toBe('running')
  })
})

describe('trials', () => {
  it('does not start again what took the page down', () => {
    const saved: Record<string, string> = {}
    const first = new EffectLedger(memory(saved))
    first.know({ m: '1' })
    expect(first.begin('m/snow/a')).toBe(true)
    let stopped: ReadonlySet<string> = new Set()
    const next = new EffectLedger(memory(saved), value => { stopped = value })
    expect(next.interrupted).toEqual(['m/snow/a'])
    expect([...stopped]).toEqual(['m/snow/a'])
    next.know({ m: '1' })
    expect([...next.stopped]).toEqual(['m/snow/a'])
    next.know({ m: '2' })
    expect(stopped.size).toBe(0)
  })

  it('trusts what was drawn smoothly or closed properly', () => {
    const saved: Record<string, string> = {}
    const ledger = new EffectLedger(memory(saved))
    ledger.know({ m: '1' })
    ledger.begin('m/a/1')
    ledger.pass('m/a/1')
    ledger.begin('m/b/1')
    ledger.settle()
    ledger.begin('m/c/1')
    ledger.begin('m/c/1')
    ledger.end('m/c/1')
    expect(ledger.isOnTrial('m/c/1')).toBe(true)
    ledger.end('m/c/1')
    expect(new EffectLedger(memory(saved)).interrupted).toEqual([])
    ledger.begin('m/a/1')
    expect(ledger.isOnTrial('m/a/1')).toBe(false)
  })

  it('does not draw when nothing can be written down, and survives a broken record', () => {
    expect(new EffectLedger(memory({}, true)).begin('m/a/1')).toBe(false)
    expect(new EffectLedger(memory({ 'mod-effect-trials': '{"passed":3,"trials":' })).stopped.size).toBe(0)
    expect(new EffectLedger(memory({ 'mod-effect-trials': 'null' })).stopped.size).toBe(0)
  })
})

describe('uniforms', () => {
  const sizes = { amount: 1, tint: 3, sky: 4, at: 2 }

  it('takes numbers, switches, lists and colours, and nothing else', () => {
    expect(uniformValues(sizes, { amount: true, tint: '#ff0000', sky: '#80ff0000', at: [1, '2'] }))
      .toMatchObject({ amount: [1], tint: [1, 0, 0], sky: [1, 0, 0, 128 / 255] })
    expect(uniformValues(sizes, { amount: [1, 2], tint: 'red', other: 1, at: [1, null], constructor: 1 })).toEqual({})
    expect(uniformValues(sizes, null)).toEqual({})
  })

  it('gives the moment only to those who ask for it', () => {
    const moment = { resolution: [30, 20] as const, time: 1, level: 0.5, beat: 0.2, accent: [1, 0.5, 0], dark: true }
    expect(momentValues({ resolution: 2, time: 1, accent: 3, dark: 1 }, moment))
      .toEqual({ resolution: [30, 20], time: [1], accent: [1, 0.5, 0], dark: [1] })
    expect(momentValues({ accent: 4, time: 2, level: 1, beat: 1 }, moment)).toEqual({ accent: [1, 0.5, 0, 1], level: [0.5], beat: [0.2] })
  })

  it('moves the same way at every frame rate and starts over each hour', () => {
    const run = (fps: number) => {
      const clock = new ShaderClock()
      for (let frame = 0; frame < fps; frame++) clock.advance(1 / fps, 1, frame === 0 ? 1 : 0)
      return clock
    }
    expect(run(30).level).toBeCloseTo(run(120).level, 5)
    expect(run(30).time).toBeCloseTo(1)
    const clock = new ShaderClock()
    clock.advance(3601, 0, 0)
    expect(clock.time).toBeCloseTo(1.8)
    expect(clock.isQuiet).toBe(true)
  })
})

describe('sound strips', () => {
  it('rises with the loudness, holds its peaks and comes to rest', () => {
    const strips = new SoundStrips()
    for (let frame = 0; frame < 30; frame++) strips.advance(1 / 60, frame / 60, 0.8, 0)
    const loud = strips.spectrum[0]
    expect(loud).toBeGreaterThan(60)
    expect(strips.spectrum[0]).toBeGreaterThan(strips.spectrum[63 * 4])
    strips.advance(0.05, 1, 0, 0)
    expect(strips.spectrum[1]).toBeGreaterThan(strips.spectrum[0])
    for (let frame = 0; frame < 300; frame++) strips.advance(1 / 60, 1, 0, 0)
    expect(strips.spectrum[1]).toBe(0)
    expect(strips.waveform[0]).toBe(128)
    expect(strips.waveform[3]).toBe(255)
  })
})
