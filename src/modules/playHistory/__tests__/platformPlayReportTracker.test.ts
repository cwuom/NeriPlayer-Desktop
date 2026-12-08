// 移植 Android PlatformPlayReportTrackerTest
import { beforeEach, describe, expect, it } from 'vitest'
import { PlatformPlayReportTracker, type PlatformPlayFinished, type PlatformPlayHeartbeat } from '../platformPlayReportTracker'

interface Song {
  id: number
  name: string
  durationMs: number
}

let elapsed = 0
let tracker: PlatformPlayReportTracker<Song>

const song = (id: number, durationMs = 200_000): Song => ({ id, name: `song${id}`, durationMs })
const advance = (ms: number) => { elapsed += ms }

function single<E>(events: E[]): E {
  expect(events).toHaveLength(1)
  return events[0]!
}

function finished(events: unknown[]): PlatformPlayFinished<Song> {
  const event = single(events) as PlatformPlayFinished<Song>
  expect(event.kind).toBe('finished')
  return event
}

function heartbeat(events: unknown[]): PlatformPlayHeartbeat<Song> {
  const event = single(events) as PlatformPlayHeartbeat<Song>
  expect(event.kind).toBe('heartbeat')
  return event
}

describe('PlatformPlayReportTracker', () => {
  beforeEach(() => {
    elapsed = 0
    tracker = new PlatformPlayReportTracker<Song>({
      songKey: item => String(item.id),
      durationMs: item => item.durationMs,
      heartbeatIntervalMs: 15_000,
      now: () => elapsed,
    })
  })

  it('switching songs finishes the previous listen with only real playing time', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    advance(20_000)
    tracker.onProgress(20_000)
    tracker.onPlayingChanged(false)
    advance(60_000)
    tracker.onPlayingChanged(true)
    advance(10_000)
    tracker.onProgress(30_000)

    const done = finished(tracker.onSongChanged(song(2)))

    expect(done.song.id).toBe(1)
    expect(done.listenedMs).toBe(30_000)
    expect(done.positionMs).toBe(30_000)
    expect(done.completed).toBe(false)
  })

  it('song that never played does not produce a report', () => {
    tracker.onSongChanged(song(1))
    advance(30_000)

    expect(tracker.onSongChanged(song(2))).toEqual([])
  })

  it('auto advance near the end is reported as completed', () => {
    tracker.onSongChanged(song(1, 100_000))
    tracker.onPlayingChanged(true)
    advance(99_000)
    tracker.onProgress(99_000)

    expect(finished(tracker.onSongChanged(song(2))).completed).toBe(true)
  })

  it('repeat one wrap is reported as a finished listen and starts a new session', () => {
    tracker.onSongChanged(song(1, 60_000))
    tracker.onPlayingChanged(true)
    advance(59_000)
    tracker.onProgress(59_000)
    advance(1_500)

    const wrap = finished(tracker.onProgress(500))
    expect(wrap.completed).toBe(true)
    expect(wrap.listenedMs).toBe(60_500)
    expect(wrap.positionMs).toBe(59_000)

    advance(20_000)
    tracker.onProgress(20_500)
    const second = finished(tracker.onSongChanged(song(2)))
    expect(second.listenedMs).toBe(20_000)
    expect(second.completed).toBe(false)
  })

  it('stopping at the end of the queue settles the listen once', () => {
    tracker.onSongChanged(song(1, 60_000))
    tracker.onPlayingChanged(true)
    advance(58_500)
    tracker.onProgress(58_500)

    const done = finished(tracker.onPlayingChanged(false))
    expect(done.completed).toBe(true)
    expect(done.listenedMs).toBe(58_500)
    expect(tracker.onProgress(0)).toEqual([])
    expect(tracker.onSongChanged(song(2))).toEqual([])
  })

  it('stale position from the previous track is not treated as a repeat', () => {
    tracker.onSongChanged(song(1, 40_000))
    tracker.onPlayingChanged(true)
    tracker.onProgress(39_000)
    advance(200)

    expect(tracker.onProgress(0)).toEqual([])
    advance(10_000)
    const done = finished(tracker.onSongChanged(song(2)))
    expect(done.listenedMs).toBe(10_200)
    expect(done.completed).toBe(false)
  })

  it('heartbeats follow listened time and pauses add one with the paused position', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    advance(10_000)
    expect(tracker.onProgress(10_000)).toEqual([])
    advance(6_000)
    expect(heartbeat(tracker.onProgress(16_000)).listenedMs).toBe(16_000)

    advance(4_000)
    tracker.onProgress(20_000)
    const paused = heartbeat(tracker.onPlayingChanged(false))
    expect(paused.listenedMs).toBe(20_000)
    expect(paused.positionMs).toBe(20_000)

    advance(30_000)
    expect(tracker.onProgress(20_000)).toEqual([])
    expect(tracker.onPlayingChanged(true)).toEqual([])
    expect(tracker.onPlayingChanged(false)).toEqual([])
  })

  it('playback state without a song never reports', () => {
    expect(tracker.onPlayingChanged(true)).toEqual([])
    advance(30_000)
    expect(tracker.onProgress(30_000)).toEqual([])
    expect(tracker.onPlayingChanged(false)).toEqual([])
    expect(tracker.onSongChanged(null)).toEqual([])
  })

  it('time asleep while still marked as playing is not counted as listening', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    tracker.onProgress(0)
    advance(5_000)
    tracker.onProgress(5_000)
    // 系统睡眠一小时，唤醒后进度只往前走了 1 秒
    advance(3_600_000)
    expect(tracker.onProgress(6_000)).toEqual([])

    const done = finished(tracker.onSongChanged(song(2)))
    expect(done.listenedMs).toBe(6_000)
    expect(done.listenedMs).toBeLessThan(30_000)
  })

  it('waking up and switching songs before any progress drops the slept time', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    tracker.onProgress(0)
    advance(10_000)
    tracker.onProgress(10_000)
    advance(3_600_000)

    expect(finished(tracker.onSongChanged(song(2))).listenedMs).toBe(10_000)
  })

  it('time before the first progress of a session only counts as far as the song advanced', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    // 第一次进度到达前墙钟走了 60 秒，歌只播到第 1 秒
    advance(60_000)
    tracker.onProgress(1_000)
    advance(20_000)
    tracker.onProgress(21_000)

    expect(finished(tracker.onSongChanged(song(2))).listenedMs).toBe(21_000)
  })

  it('waiting without any progress is never counted as listening', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    // 首个进度到达前卡住 60 秒就切歌
    advance(60_000)
    expect(tracker.onSongChanged(song(2))).toEqual([])

    tracker.onPlayingChanged(true)
    advance(60_000)
    expect(tracker.onPlayingChanged(false)).toEqual([])
    expect(tracker.onSongChanged(song(3))).toEqual([])
  })

  it('a session resumed mid-song keeps the time listened before its first progress', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    advance(2_000)
    tracker.onProgress(120_000)
    advance(10_000)
    tracker.onProgress(130_000)

    expect(finished(tracker.onSongChanged(song(2))).listenedMs).toBe(12_000)
  })

  it('progress events that pause briefly or run faster than the clock still count wall time', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    tracker.onProgress(0)
    // 短暂缓冲时进度不动，墙钟照常计入
    advance(20_000)
    tracker.onProgress(0)
    // 倍速播放进度比墙钟快，只按墙钟计
    advance(10_000)
    tracker.onProgress(20_000)

    expect(finished(tracker.onSongChanged(song(2))).listenedMs).toBe(30_000)
  })

  it('metadata refresh of the same song keeps the session', () => {
    tracker.onSongChanged(song(1))
    tracker.onPlayingChanged(true)
    advance(40_000)
    // 与 Android 不同，一个进度都没收到的等待不计入收听，这里先给出歌确实在播的进度
    tracker.onProgress(40_000)

    expect(tracker.onSongChanged({ ...song(1), name: 'renamed' })).toEqual([])
    const done = finished(tracker.onSongChanged(null))
    expect(done.song.name).toBe('renamed')
    expect(done.listenedMs).toBe(40_000)
  })
})
