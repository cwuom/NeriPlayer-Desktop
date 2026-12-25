import { describe, expect, it } from 'vitest'
import type { ModSourceSpec } from '../../types'
import { favoriteChanges } from '../favorites'
import { shownTextOf } from '../shownText'
import { errorReason, outputKind, qualityReport, timerReport } from '../signals'

const spec = (levels: ModSourceSpec['levels'], qualities: string[] = []) => ({ levels, qualities, methods: [] }) as unknown as ModSourceSpec

describe('what a mod is told about the player', () => {
  it('sorts failures into the three the phone knows', () => {
    expect(['requires_login', 'mod_sign_in'].map(errorReason)).toEqual(['login', 'login'])
    expect(['no_permission', 'no_play_url', 'mod_refused', 'mod_unavailable'].map(errorReason)).toEqual(Array(4).fill('unavailable'))
    expect([null, 'stream_error', 'mod_network'].map(errorReason)).toEqual(Array(3).fill('playback'))
  })

  it('reads the two lines a mod writes for the system', () => {
    expect(shownTextOf(' 第一行\r\n\n 第二行 ')).toEqual({ title: '第一行 第二行', subtitle: null })
    expect(shownTextOf({ subtitle: 'x'.repeat(300) })).toEqual({ title: null, subtitle: 'x'.repeat(200) })
    expect([null, '', { title: '  ' }, [], { other: 1 }].map(shownTextOf)).toEqual(Array(5).fill(null))
  })

  it('guesses the kind of an output from its name and says no more than that', () => {
    expect(outputKind('MacBook Pro扬声器')).toBe('speaker')
    expect(outputKind('AirPods Pro')).toBe('bluetooth')
    expect(outputKind('FiiO USB DAC')).toBe('usb')
    expect(outputKind('External Headphones')).toBe('wired')
    expect(outputKind('system_default')).toBe('other')
  })

  it('names the timers like the phone', () => {
    expect(timerReport('countdown', 60_000)).toEqual({ mode: 'countdown', totalMs: 60_000 })
    expect([timerReport('end_of_track', 0).mode, timerReport('end_of_queue', 0).mode, timerReport(null, 0).mode]).toEqual(['song', 'queue', null])
  })

  it('maps the quality of each platform to the common ones', () => {
    const quality = (source: 'netease' | 'qq' | 'youtube' | 'bilibili' | 'local' | 'subsonic', qualityKey?: string) =>
      qualityReport({ source, qualityKey }, null).quality
    expect(quality('netease', 'jymaster')).toBe('hires')
    expect(quality('youtube', 'very_high')).toBe('high')
    expect(quality('bilibili', 'low')).toBe('standard')
    expect(['standard', 'high', 'lossless'].map(key => quality('qq', key))).toEqual(['standard', 'high', 'lossless'])
    expect([quality('local', 'raw'), quality('subsonic', 'raw'), quality('netease')]).toEqual([null, null, null])
  })

  it('gives the level a mod named itself, and the closest common one', () => {
    const own = spec([{ id: 'master', title: '臻品母带', detail: null, like: 'hires' }], ['master'])
    expect(qualityReport({ source: 'mod', qualityKey: 'mod:master', codec: 'FLAC', bitrate: 900 }, own)).toEqual({
      quality: 'hires', level: 'master', codec: 'FLAC', bitrateKbps: 900, sampleRateHz: null, bitDepth: null,
    })
    expect(qualityReport({ source: 'mod', qualityKey: 'exhigh' }, own)).toMatchObject({ quality: 'high', level: null })
  })
})

describe('changes of the favorites', () => {
  const songs = (...ids: string[]) => ids.map(id => ({ id }))
  it('finds what was added and removed, not what was moved', () => {
    expect(favoriteChanges(songs('a', 'b'), songs('b', 'c'))).toEqual([{ song: { id: 'c' }, favorite: true }, { song: { id: 'a' }, favorite: false }])
    expect(favoriteChanges(songs('a', 'b'), songs('b', 'a'))).toEqual([])
  })
  it('does not report an import song by song', () => {
    expect(favoriteChanges([], songs(...Array.from({ length: 21 }, (_, index) => String(index))))).toEqual([])
  })
})
