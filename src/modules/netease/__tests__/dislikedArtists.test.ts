import { describe, expect, it } from 'vitest'
import { neteaseArtistsOfSong, neteaseNameOnlyArtistsOfSong } from '@/modules/library/artistNavigation'
import {
  artistIdentityKey, dislikeArtistChoices, dislikeArtistKey, dislikeArtistKeys, filterDislikedArtists, isBlockingAt,
  type DislikeEntry,
} from '../dislikedArtists'

function entry(key: string, overrides: Partial<DislikeEntry> = {}): DislikeEntry {
  return {
    key, kind: 'ARTIST', permanent: false, suppressCount: null, suppressUsed: 0, blockUntilMs: null,
    createdAtMs: 0, updatedAtMs: 0, title: null, subtitle: null, ...overrides,
  }
}

// 样例与 Android DislikeArtistKeyTest 相同：两端算出的 key 不同，同步过来的标记就不生效
describe('artist keys match Android DislikeArtistKeyTest', () => {
  it('adds id and name keys for every structured artist next to the legacy combination', () => {
    const artists = [{ id: 7, name: ' Beta ' }, { id: 0, name: ' Alpha ' }, { id: 8, name: ' ' }, { id: -1, name: '' }]
    expect(dislikeArtistKeys('other artist', artists))
      .toEqual(new Set(['netease-artist:7', 'artist:beta', 'artist:alpha', 'netease-artist:8', 'alpha/beta']))
  })

  it('splits the display artist and keeps the legacy string when there is no artist list', () => {
    expect(dislikeArtistKeys(' Beta // Alpha /  ', [])).toEqual(new Set(['artist:beta', 'artist:alpha', 'beta // alpha /']))
  })

  it('prefers the provider id for new marks', () => {
    expect(dislikeArtistKey(7, ' Alpha ')).toBe('netease-artist:7')
    expect(dislikeArtistKey(0, ' Alpha ')).toBe('artist:alpha')
  })

  it('builds the legacy combination independent of artist order', () => {
    expect(artistIdentityKey('x', [{ id: 2, name: 'b' }, { id: 1, name: 'A' }]))
      .toBe(artistIdentityKey('y', [{ id: 1, name: 'A' }, { id: 2, name: 'b' }]))
  })
})

// 样例与 Android MoreOptionsDislikeActionsTest 相同
describe('artist choices match Android MoreOptionsDislikeActionsTest', () => {
  const duet = [{ id: 7, name: 'A-Lin' }, { id: 3684, name: '林俊杰' }]

  it('offers one choice per artist keyed by id', () => {
    const choices = dislikeArtistChoices('A-Lin / 林俊杰', duet)
    expect(choices.map(choice => choice.name)).toEqual(['A-Lin', '林俊杰'])
    expect(choices.map(choice => choice.keys[0])).toEqual(['netease-artist:7', 'netease-artist:3684'])
  })

  it('covers name keys written before the artist id was known', () => {
    const [choice] = dislikeArtistChoices('Beyond', [{ id: 11127, name: 'Beyond' }])
    expect(choice.keys).toEqual(['netease-artist:11127', 'artist:beyond', 'beyond'])
  })

  it('covers every key the matcher uses', () => {
    const keys = dislikeArtistChoices('A-Lin / 林俊杰', duet).flatMap(choice => choice.keys)
    expect(new Set(keys)).toEqual(dislikeArtistKeys('A-Lin / 林俊杰', duet))
  })

  it('falls back to names without artist ids and drops repeats', () => {
    expect(dislikeArtistChoices('周杰伦/费玉清', []).map(choice => choice.keys[0])).toEqual(['artist:周杰伦', 'artist:费玉清'])
    expect(dislikeArtistChoices('A / a', [])).toHaveLength(1)
    expect(dislikeArtistChoices(' / ', [])).toEqual([])
  })
})

describe('collaborations with an artist that has no id', () => {
  const linked = [{ id: 7, name: 'Alpha' }]

  it('matches the name-only artist without changing the legacy key Android wrote', () => {
    const keys = dislikeArtistKeys('Alpha / Beta', linked, ['Beta'])
    expect(keys).toEqual(new Set(['netease-artist:7', 'artist:alpha', 'artist:beta', 'alpha']))
    expect(filterDislikedArtists([{ item: 'collab', artistKeys: keys }], [entry('artist:beta')], 0).accepted).toEqual([])
  })

  it('offers the name-only artist as a separate choice under its name key alone', () => {
    const choices = dislikeArtistChoices('Alpha / Beta', linked, [' Beta ', 'beta'])
    expect(choices).toEqual([
      { name: 'Alpha', keys: ['netease-artist:7', 'artist:alpha', 'alpha'] },
      { name: 'Beta', keys: ['artist:beta'] },
    ])
  })

  it('does not list an artist twice when one of the two entries has no id', () => {
    expect(dislikeArtistChoices('Alpha', linked, [' alpha '])).toHaveLength(1)
  })
})

// 判定样例取自 Android DislikeMatchPolicyTest
describe('isBlockingAt', () => {
  it('keeps permanent and rule-less entries blocking forever', () => {
    expect(isBlockingAt(entry('a', { permanent: true, suppressCount: 3, suppressUsed: 3, blockUntilMs: 1 }), 10_000)).toBe(true)
    expect(isBlockingAt(entry('a', { suppressUsed: 50 }), Number.MAX_SAFE_INTEGER)).toBe(true)
  })

  it('stops at the deadline or the skip limit, whichever comes first', () => {
    expect(isBlockingAt(entry('a', { blockUntilMs: 10_000 }), 9_999)).toBe(true)
    expect(isBlockingAt(entry('a', { blockUntilMs: 10_000 }), 10_000)).toBe(false)
    expect(isBlockingAt(entry('a', { suppressCount: 3, suppressUsed: 2 }), 0)).toBe(true)
    expect(isBlockingAt(entry('a', { suppressCount: 3, suppressUsed: 3 }), 0)).toBe(false)
    expect(isBlockingAt(entry('a', { suppressCount: 3, blockUntilMs: 10_000 }), 1)).toBe(true)
    expect(isBlockingAt(entry('a', { suppressCount: 3, blockUntilMs: 10_000 }), 10_000)).toBe(false)
  })
})

describe('filterDislikedArtists', () => {
  const candidate = (item: string, ...keys: string[]) => ({ item, artistKeys: new Set(keys) })

  it('blocks a collaboration by any of its artists, by id or name', () => {
    const keys = dislikeArtistKeys('First / Second', [{ id: 22, name: ' Second ' }, { id: 11, name: 'First' }])
    for (const key of ['netease-artist:11', 'netease-artist:22', 'artist:first', 'artist:second']) {
      const result = filterDislikedArtists([{ item: 'collab', artistKeys: keys }], [entry(key)], 0)
      expect(result.accepted).toEqual([])
    }
  })

  it('counts a skip once per batch and never against permanent, dated or legacy entries', () => {
    const counted = entry('artist:a', { suppressCount: 2 })
    const permanent = entry('artist:b', { permanent: true, suppressCount: 2 })
    const dated = entry('artist:c', { blockUntilMs: 10 })
    const result = filterDislikedArtists([
      candidate('1', 'artist:a'), candidate('2', 'artist:a'), candidate('3', 'artist:c'), candidate('4', 'artist:d'),
    ], [counted, dated, permanent], 0)
    expect(result.accepted).toEqual(['4'])
    expect(result.rejected).toEqual([counted])

    // 合唱同时命中永久和计次条目时，不消耗计次条目的次数
    expect(filterDislikedArtists([candidate('5', 'artist:a', 'artist:b')], [counted, permanent], 0).rejected).toEqual([])
  })

  it('reports songs let through by a used-up limit until the release was announced', () => {
    const used = entry('artist:a', { suppressCount: 2, suppressUsed: 2 })
    expect(filterDislikedArtists([candidate('1', 'artist:a')], [used], 0).released.get('1')).toBe(used)
    // 提示过之后记成 count + 1
    const announced = entry('artist:a', { suppressCount: 2, suppressUsed: 3 })
    const later = filterDislikedArtists([candidate('1', 'artist:a')], [announced], 0)
    expect(later.accepted).toEqual(['1'])
    expect(later.released.size).toBe(0)
  })
})

describe('neteaseArtistsOfSong', () => {
  it('reads artists only when ar has no valid artist', () => {
    const artists = [{ id: 2, name: ' B ' }]
    expect(neteaseArtistsOfSong({ ar: [{ id: 1, name: 'A' }], artists })).toEqual([{ id: 1, name: 'A' }])
    expect(neteaseArtistsOfSong({ ar: [{ id: 0, name: 'A' }, null], artists })).toEqual([{ id: 2, name: 'B' }])
    expect(neteaseArtistsOfSong({ ar: 'A' })).toEqual([])
    expect(neteaseArtistsOfSong(null)).toEqual([])
  })

  it('reports artists without an id separately, from the same list as the linked ones', () => {
    const song = { ar: [{ id: 7, name: 'Alpha' }, { id: 0, name: ' Beta ' }, { name: 'Gamma' }, { id: 0, name: ' ' }], artists: [{ id: 0, name: 'X' }] }
    expect(neteaseArtistsOfSong(song)).toEqual([{ id: 7, name: 'Alpha' }])
    expect(neteaseNameOnlyArtistsOfSong(song)).toEqual(['Beta', 'Gamma'])
    // 没有任何 id 时由展示的歌手名兜底
    expect(neteaseNameOnlyArtistsOfSong({ ar: [{ id: 0, name: 'A' }] })).toEqual([])
    expect(neteaseNameOnlyArtistsOfSong(null)).toEqual([])
  })
})
