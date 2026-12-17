import { describe, expect, it } from 'vitest'
import { listedMoodCount, summarizeMoodListening } from '../moodListening'
import type { MoodShare, TrackMood } from '../musicMood'

function mood(moods: MoodShare[], tags: string[] = []): TrackMood {
  return { moods, tags, bpm: null, source: 'netease', supplement: null }
}

const tracks = [
  { identityKey: 'a', totalListenMs: 600 },
  { identityKey: 'b', totalListenMs: 300 },
  { identityKey: 'c', totalListenMs: 100 },
  { identityKey: 'unknown', totalListenMs: 5_000 },
]

describe('summarizeMoodListening', () => {
  it('splits listening time by mood share and leaves unrecognised songs out of the total', () => {
    const result = summarizeMoodListening(tracks, {
      a: mood([{ mood: 'sad', weight: 0.5 }, { mood: 'lonely', weight: 0.5 }]),
      b: mood([{ mood: 'sad', weight: 1 }]),
      c: mood([{ mood: 'happy', weight: 1 }]),
    }, 5)
    expect(result.analyzedTracks).toBe(3)
    expect(result.moods.map(entry => [entry.mood, entry.share])).toEqual([['sad', 0.6], ['lonely', 0.3], ['happy', 0.1]])
    expect(result.moods.reduce((sum, entry) => sum + entry.share, 0)).toBeCloseTo(1)
  })

  it('ranks the songs of a mood by that mood alone and keeps their full listening time', () => {
    const { moods } = summarizeMoodListening(tracks, {
      a: mood([{ mood: 'sad', weight: 0.3 }, { mood: 'calm', weight: 0.7 }]),
      b: mood([{ mood: 'sad', weight: 1 }]),
      c: mood([{ mood: 'sad', weight: 1 }]),
    }, 2)
    expect(moods.find(entry => entry.mood === 'sad')?.tracks).toEqual([tracks[1], tracks[0]])
  })

  it('counts tags separately; a song with tags only is not a recognised mood', () => {
    const result = summarizeMoodListening(tracks, {
      a: mood([], ['流行', '华语']),
      b: mood([{ mood: 'happy', weight: 1 }], ['流行']),
    }, 5)
    expect(result.analyzedTracks).toBe(1)
    expect(result.tags).toEqual([
      { tag: '流行', listenMs: 900, trackCount: 2 },
      { tag: '华语', listenMs: 600, trackCount: 1 },
    ])
  })

  it('orders equal shares by mood order and drops moods without listening time', () => {
    const result = summarizeMoodListening(
      [{ identityKey: 'a', totalListenMs: 100 }, { identityKey: 'silent', totalListenMs: 0 }],
      { a: mood([{ mood: 'tense', weight: 0.5 }, { mood: 'happy', weight: 0.5 }]), silent: mood([{ mood: 'calm', weight: 1 }]) },
      5,
    )
    expect(result.moods.map(entry => entry.mood)).toEqual(['happy', 'tense'])
  })
})

describe('listedMoodCount', () => {
  const count = (...shares: number[]) => listedMoodCount(shares.map(share => ({ share })))

  it('merges only tiny moods, and never a single one', () => {
    expect(count()).toBe(0)
    expect(count(0.3, 0.2, 0.2, 0.1, 0.1, 0.05, 0.03, 0.01, 0.01)).toBe(9)
    expect(count(0.6, 0.39, 0.005, 0.005)).toBe(2)
    expect(count(0.6, 0.39, 0.01)).toBe(3)
  })
})
