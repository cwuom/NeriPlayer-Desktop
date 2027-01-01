import { describe, expect, it } from 'vitest'
import type { DislikeEntry } from '../dislikedArtists'
import { DislikeRules, filterDisliked, songDislikeKeys } from '../dislikeRules'

function entry(key: string, overrides: Partial<DislikeEntry> = {}): DislikeEntry {
  return {
    key, kind: key.startsWith('netease:') ? 'SONG' : 'ARTIST', permanent: false, suppressCount: null, suppressUsed: 0,
    blockUntilMs: null, createdAtMs: 0, updatedAtMs: 0, title: null, subtitle: null, ...overrides,
  }
}

const candidate = (item: string, song: string, ...artists: string[]) => ({
  item, keys: { song, artists: new Set(artists), unnumbered: new Set<string>() },
})
const filter = (candidates: Array<ReturnType<typeof candidate>>, entries: DislikeEntry[]) =>
  filterDisliked(candidates, new DislikeRules(entries), 0)

describe('dislike rules', () => {
  it('blocks a collaboration by any of its artists, by id or name', () => {
    const keys = songDislikeKeys({ id: 'netease:1', artist: 'First / Second' }, [{ id: 22, name: ' Second ' }, { id: 11, name: 'First' }])
    for (const key of ['netease-artist:11', 'netease-artist:22', 'artist:first', 'artist:second']) {
      expect(new DislikeRules([entry(key)]).blocking(keys, 0)?.key).toBe(key)
    }
    expect(new DislikeRules([entry('artist:third')]).blocking(keys, 0)).toBeUndefined()
  })

  it('matches the artist without an id in a collaboration', () => {
    const keys = songDislikeKeys({ id: 'netease:1', artist: 'Alpha / Beta' }, [{ id: 7, name: 'Alpha' }], ['Beta'])
    expect(new DislikeRules([entry('artist:beta')]).blocking(keys, 0)?.key).toBe('artist:beta')
  })

  it('finds an artist saved by number in a queue song that only knows the names', () => {
    const rules = new DislikeRules([entry('netease-artist:7', { title: 'Beta' })])
    const blocks = (id: string, artist: string, over = {}) => !!rules.blocking(songDislikeKeys({ id, artist, ...over }), 0)
    expect(blocks('netease:1', 'Alpha / BETA')).toBe(true)
    expect(blocks('netease:1', 'Alpha/Beta')).toBe(false)
    // 别的平台上的同名歌手不一定是同一位
    expect(blocks('bilibili:1', 'Beta')).toBe(false)
    expect(blocks('netease:1', 'renamed', { syncPayload: { originalArtist: 'Beta' } })).toBe(true)
    // 编号对不上，就是同名的另一位
    expect(rules.blocking(songDislikeKeys({ id: 'netease:1', artist: 'Beta' }, [{ id: 8, name: 'Beta' }]), 0)).toBeUndefined()
  })

  it('also finds an artist in the comma list of a playlist page, and a name that has a comma itself', () => {
    const rules = new DislikeRules([
      entry('netease-artist:7', { title: 'Beta' }), entry('netease-artist:8', { title: 'Tyler, The Creator' }),
    ])
    const blocks = (artist: string) => !!rules.blocking(songDislikeKeys({ id: 'netease:1', artist }), 0)
    expect(['Alpha, Beta', 'Alpha / Beta', 'Tyler, The Creator', 'Tyler', 'Alphabeta, Gamma'].map(blocks))
      .toEqual([true, true, true, false, false])
  })

  it('knows when the next dated entry runs out and which entries still block', () => {
    const rules = new DislikeRules([entry('netease:1', { blockUntilMs: 50 }), entry('netease:2', { blockUntilMs: 20 }), entry('netease:3', { permanent: true })])
    expect([rules.nextDeadline(0), rules.nextDeadline(20), rules.nextDeadline(50)]).toEqual([20, 50, null])
    expect([...rules.blockedKeys(30)]).toEqual(['SONG|netease:1', 'SONG|netease:3'])
  })

  it('keeps songs and artists apart even when the keys are the same', () => {
    const song = candidate('1', 'netease:1', 'artist:a')
    expect(filter([song], [entry('netease:1')]).accepted).toEqual([])
    expect(filter([song], [entry('netease:1', { kind: 'ARTIST' }), entry('artist:a', { kind: 'SONG' })]).accepted).toEqual(['1'])
  })
})

describe('filterDisliked', () => {
  it('counts a skip once per batch and never against permanent, dated or legacy entries', () => {
    const counted = entry('artist:a', { suppressCount: 2 })
    const countedSong = entry('netease:6', { suppressCount: 1 })
    const permanent = entry('artist:b', { permanent: true, suppressCount: 2 })
    const dated = entry('artist:c', { blockUntilMs: 10 })
    const entries = [counted, dated, permanent, countedSong]
    const result = filter([
      candidate('1', 'netease:1', 'artist:a'), candidate('2', 'netease:2', 'artist:a'),
      candidate('3', 'netease:3', 'artist:c'), candidate('4', 'netease:4', 'artist:d'), candidate('6', 'netease:6'),
    ], entries)
    expect(result.accepted).toEqual(['4'])
    expect(result.rejected).toEqual([counted, countedSong])

    // 同时命中永久和计次条目时，不消耗计次条目的次数
    expect(filter([candidate('5', 'netease:6', 'artist:a', 'artist:b')], entries).rejected).toEqual([])
  })

  it('reports songs let through by a used-up limit until the release was announced', () => {
    for (const key of ['artist:a', 'netease:1']) {
      const song = candidate('1', 'netease:1', 'artist:a')
      const used = entry(key, { suppressCount: 2, suppressUsed: 2 })
      expect(filter([song], [used]).released.get('1')).toBe(used)
      // 提示过之后记成 count + 1
      const later = filter([song], [entry(key, { suppressCount: 2, suppressUsed: 3 })])
      expect(later.accepted).toEqual(['1'])
      expect(later.released.size).toBe(0)
    }
  })
})
