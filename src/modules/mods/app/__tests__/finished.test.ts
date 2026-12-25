import { describe, expect, it } from 'vitest'
import { PlatformPlayReportTracker } from '@/modules/playHistory/platformPlayReportTracker'
import { FinishedSongs } from '../finished'

interface Song { id: string, durationMs: number }
const [first, second]: Song[] = [{ id: 'a', durationMs: 60_000 }, { id: 'b', durationMs: 60_000 }]

function listener() {
  let now = 0
  const finished = new FinishedSongs<Song>(new PlatformPlayReportTracker<Song>({
    songKey: ({ id }) => id, durationMs: ({ durationMs }) => durationMs, now: () => now,
  }), ({ id }) => id)
  return (song: Song | null, playing: boolean, positionMs: number, waitMs = 0) => {
    now += waitMs
    return finished.follow(song, playing, positionMs).map(({ song: heard, listenedMs, completed }) => [heard.id, listenedMs, completed])
  }
}

describe('how long a song was heard', () => {
  it('reports the song that was left, with the time it really played', () => {
    const at = listener()
    at(first, true, 0)
    at(first, true, 5_000, 5_000)
    expect(at(second, true, 5_000)).toEqual([['a', 5_000, false]])
  })

  it('does not count the end of the last song for the next one', () => {
    const at = listener()
    at(first, true, 0)
    at(first, true, 59_500, 59_500)
    expect(at(second, true, 59_500)).toEqual([['a', 59_500, true]])
    // 进度还停在上一首的片尾
    expect(at(second, true, 59_500, 100)).toEqual([])
    expect(at(second, true, 200, 100)).toEqual([])
  })

  it('ignores a song that only sounded for a moment', () => {
    const at = listener()
    at(first, true, 0)
    at(first, true, 300, 300)
    expect(at(second, true, 0)).toEqual([])
  })
})
