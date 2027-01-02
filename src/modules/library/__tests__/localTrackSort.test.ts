import { describe, expect, it } from 'vitest'
import { sortLocalTracks } from '../localTrackSort'

const track = (id: string, extra: object = {}) => ({ id, title: id, artist: 'A', album: 'B', durationMs: 1, ...extra })
const ids = (tracks: { id: string }[]) => tracks.map(item => item.id)

describe('sorting songs', () => {
  it('puts songs without an added time last in both directions', () => {
    const tracks = [track('unknown'), track('new', { addedAt: 200 }), track('zero', { addedAt: 0 }), track('old', { addedAt: 100 })]
    expect(ids(sortLocalTracks(tracks, 'added'))).toEqual(['old', 'new', 'unknown', 'zero'])
    expect(ids(sortLocalTracks(tracks, 'added', true))).toEqual(['new', 'old', 'unknown', 'zero'])
  })

  it.each(['title', 'artist', 'album'] as const)('puts songs without a %s last in both directions', (by) => {
    const tracks = [track('blank', { [by]: ' ' }), track('b', { [by]: 'Song 10' }), track('a', { [by]: 'song 2' })]
    expect(ids(sortLocalTracks(tracks, by))).toEqual(['a', 'b', 'blank'])
    expect(ids(sortLocalTracks(tracks, by, true))).toEqual(['b', 'a', 'blank'])
  })

  it('counts songs never heard as zero plays and puts an unknown length last', () => {
    const tracks = [track('often', { plays: 9 }), track('never', { durationMs: 0 }), track('once', { plays: 1, durationMs: 5 })]
    expect(ids(sortLocalTracks(tracks, 'plays'))).toEqual(['never', 'once', 'often'])
    expect(ids(sortLocalTracks(tracks, 'plays', true))).toEqual(['often', 'once', 'never'])
    expect(ids(sortLocalTracks(tracks, 'duration'))).toEqual(['often', 'once', 'never'])
    expect(ids(sortLocalTracks(tracks, 'duration', true))).toEqual(['once', 'often', 'never'])
  })

  it('sorts by modified time and length, and leaves the input alone', () => {
    const tracks = [track('long', { durationMs: 9, fileModifiedMs: 1 }), track('short', { durationMs: 3, fileModifiedMs: 5 })]
    expect(ids(sortLocalTracks(tracks, 'duration'))).toEqual(['short', 'long'])
    expect(ids(sortLocalTracks(tracks, 'modified', true))).toEqual(['short', 'long'])
    expect(ids(sortLocalTracks(tracks, 'default', true))).toEqual(['short', 'long'])
    expect(ids(tracks)).toEqual(['long', 'short'])
  })
})
