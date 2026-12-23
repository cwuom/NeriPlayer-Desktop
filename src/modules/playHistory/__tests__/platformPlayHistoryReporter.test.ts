// 移植 Android PlatformPlayHistoryReporterTest，并覆盖桌面端的目标解析与开关订阅
import { beforeEach, describe, expect, it } from 'vitest'
import { nextTick, reactive } from 'vue'
import type { TrackInfo } from '@/types/track'
import { hasPageWork } from '@/modules/persistence/pageWork'
import { PlatformPlayReportTracker, type PlatformPlayFinished } from '../platformPlayReportTracker'
import {
  PlatformPlayHistoryReporter,
  biliPlayedSeconds,
  directBiliPlayHistoryTarget,
  platformPlayHistoryTarget,
  resolveBiliPlayHistoryTarget,
  shouldScrobble,
  watchPlatformPlayHistory,
  type BiliPlayHistoryTarget,
  type NeteaseScrobbleRequest,
  type PlatformPlayHistoryPort,
  type PlayHistoryPlatform,
  type PlayHistorySyncFlags,
} from '../platformPlayHistoryReporter'

const TARGET: BiliPlayHistoryTarget = { aid: 170001, bvid: 'BV17x411w7KC', cid: 279786 }

class FakePort implements PlatformPlayHistoryPort {
  biliTarget: BiliPlayHistoryTarget | null = TARGET
  scrobbles: NeteaseScrobbleRequest[] = []
  biliReports: Array<[BiliPlayHistoryTarget, number]> = []
  /** 每条上报带的会话号，按发出顺序 */
  reportSessions: number[] = []
  biliResolutions = 0
  serverScrobbles: Array<[string, number]> = []
  resolveGate: Promise<void> | null = null
  scrobbleGate: Promise<void> | null = null
  signedIn = true
  begun: PlayHistoryPlatform[] = []
  ended: Array<[PlayHistoryPlatform, number]> = []
  private lastSession = 0

  async beginSession(platform: PlayHistoryPlatform) {
    this.begun.push(platform)
    return this.signedIn ? ++this.lastSession : null
  }

  async endSession(platform: PlayHistoryPlatform, session: number) {
    this.ended.push([platform, session])
  }

  async scrobbleNetease(request: NeteaseScrobbleRequest, session: number) {
    this.scrobbles.push(request)
    this.reportSessions.push(session)
    await this.scrobbleGate
  }

  async resolveBiliTarget() {
    this.biliResolutions++
    await this.resolveGate
    return this.biliTarget
  }

  async reportBiliProgress(target: BiliPlayHistoryTarget, playedSec: number, session: number) {
    this.biliReports.push([target, playedSec])
    this.reportSessions.push(session)
  }

  async scrobbleServer(trackId: string, startedAtMs: number) {
    this.serverScrobbles.push([trackId, startedAtMs])
  }
}

const WALL_CLOCK_MS = 1_700_000_000_000
let elapsed = 0
let port: FakePort
const songKey = (track: TrackInfo) => `${track.source}:${track.id}`

function reporter(flags: Partial<PlayHistorySyncFlags>) {
  const created = new PlatformPlayHistoryReporter({
    port,
    songKey,
    newTracker: () => new PlatformPlayReportTracker<TrackInfo>({ songKey, durationMs: track => track.durationMs, now: () => elapsed }),
    now: () => WALL_CLOCK_MS + elapsed,
  })
  created.updateFlags({ netease: false, bili: false, server: false, ...flags })
  return created
}

function play(target: PlatformPlayHistoryReporter, song: TrackInfo, listenMs: number) {
  target.onPlayerState(song, true, 0)
  elapsed += listenMs
  target.onPlayerState(song, true, listenMs)
}

function netease(id: number, durationMs = 240_000): TrackInfo {
  return { id: String(id), title: `n${id}`, artist: 'a', album: 'Netease', durationMs, coverUrl: '', audioUrl: '', source: 'netease' }
}

function bili(durationMs = 240_000): TrackInfo {
  return {
    id: 'bilibili:BV17x411w7KC', title: 'video', artist: 'up', album: 'Bilibili|279786|BV17x411w7KC', durationMs,
    coverUrl: '', audioUrl: '', source: 'bilibili',
    syncPayload: { channelId: 'bilibili', audioId: '170001', subAudioId: '279786' },
  }
}

function serverSong(name: string, durationMs = 240_000): TrackInfo {
  return {
    id: `subsonic:v1:0d9e3c7a-4c52-4c07-9b7e-0a4f6a0f7a11:${name}`, title: name, artist: 'a', album: 'Server', durationMs,
    coverUrl: '', audioUrl: '', source: 'subsonic',
  }
}

function finishedEvent(song: TrackInfo, listenedMs: number, completed: boolean): PlatformPlayFinished<TrackInfo> {
  return { kind: 'finished', song, positionMs: listenedMs, listenedMs, sinceStartMs: listenedMs, completed }
}

const deferred = () => {
  let resolve!: () => void
  const promise = new Promise<void>(done => { resolve = done })
  return { promise, resolve }
}

const scrobbled = () => port.scrobbles.map(item => [item.songId, item.listenedSec])
const settle = async () => { for (let round = 0; round < 10; round++) await Promise.resolve() }
const biliSeconds = () => port.biliReports.map(([, seconds]) => seconds)

describe('PlatformPlayHistoryReporter', () => {
  beforeEach(() => {
    elapsed = 0
    port = new FakePort()
  })

  it('netease listen over thirty seconds is scrobbled once with listened seconds', async () => {
    const target = reporter({ netease: true })
    play(target, netease(1), 95_000)
    target.onPlayerState(netease(2), true, 0)
    await target.idle()

    expect(scrobbled()).toEqual([[1, 95]])
  })

  it('a server song is reported to its server with the moment it started playing', async () => {
    const target = reporter({ netease: true, server: true })
    elapsed = 5_000
    play(target, serverSong('first'), 20_000)
    target.onPlayerState(serverSong('first'), false, 20_000)
    // 暂停的时间不算收听，但开始时刻不能跟着往后移
    elapsed += 60_000
    target.onPlayerState(serverSong('first'), true, 20_000)
    elapsed += 15_000
    target.onPlayerState(serverSong('first'), true, 35_000)
    target.onPlayerState(serverSong('second'), true, 0)
    elapsed += 10_000
    target.onPlayerState(serverSong('second'), true, 10_000)
    target.onPlayerState(netease(1), true, 0)
    await target.idle()

    expect(port.serverScrobbles).toEqual([[serverSong('first').id, WALL_CLOCK_MS + 5_000]])
    expect(port.scrobbles).toEqual([])
  })

  it('switching to a server song that loads slowly does not count the loading as its start', async () => {
    const target = reporter({ server: true })
    play(target, netease(1), 5_000)
    // 上一首还在播时切歌，新歌先处于加载状态，20 秒后才出声
    target.onPlayerState(serverSong('slow'), false, 0)
    elapsed += 20_000
    const startedAt = WALL_CLOCK_MS + elapsed
    play(target, serverSong('slow'), 35_000)
    target.onPlayerState(netease(2), true, 0)
    await target.idle()

    expect(port.serverScrobbles).toEqual([[serverSong('slow').id, startedAt]])
  })

  it('server songs are not reported while their switch is off', async () => {
    const target = reporter({ netease: true })
    play(target, serverSong('first'), 95_000)
    target.onPlayerState(serverSong('second'), true, 0)
    await target.idle()

    expect(port.serverScrobbles).toEqual([])
    expect(target.listenedMs()).toBeNull()
  })

  it('netease scrobble carries the song duration and whether it played to the end', async () => {
    const target = reporter({ netease: true })
    play(target, netease(1, 40_000), 39_500)
    target.onPlayerState(netease(2), true, 0)
    elapsed += 50_000
    target.onPlayerState(netease(2), true, 50_000)
    target.onPlayerState(null, false, 0)
    await target.idle()

    expect(scrobbled()).toEqual([[1, 39], [2, 50]])
    expect(port.scrobbles.map(item => [item.durationSec, item.completed])).toEqual([[40, true], [240, false]])
  })

  it('short skips and disabled switches never reach netease', async () => {
    const enabled = reporter({ netease: true })
    play(enabled, netease(1), 12_000)
    enabled.onPlayerState(netease(2), true, 0)

    const disabled = reporter({ bili: true })
    play(disabled, netease(3), 90_000)
    disabled.onPlayerState(null, false, 0)
    await Promise.all([enabled.idle(), disabled.idle()])

    expect(port.scrobbles).toEqual([])
  })

  it('bili progress is reported in order and finishes with the completed marker', async () => {
    const video = bili(40_000)
    const target = reporter({ bili: true })
    target.onPlayerState(video, true, 0)
    elapsed += 16_000
    target.onPlayerState(video, true, 16_000)
    elapsed += 23_000
    target.onPlayerState(video, true, 39_000)
    target.onPlayerState(netease(9), true, 0)
    await target.idle()

    expect(biliSeconds()).toEqual([16, 39, -1])
    expect(port.biliResolutions).toBe(1)
    expect(port.scrobbles).toEqual([])
  })

  it('bili song without a resolvable target is dropped', async () => {
    port.biliTarget = null
    const target = reporter({ bili: true })
    play(target, bili(), 20_000)
    await target.idle()

    expect(port.biliReports).toEqual([])
  })

  it('both platforms enabled report each song only to its own platform', async () => {
    const target = reporter({ netease: true, bili: true })
    play(target, netease(1), 40_000)
    target.onPlayerState(bili(100_000), true, 0)
    elapsed += 16_000
    target.onPlayerState(bili(100_000), true, 16_000)
    target.onPlayerState(null, false, 0)
    await target.idle()

    expect(scrobbled()).toEqual([[1, 40]])
    expect(biliSeconds()).toEqual([16, 16])
  })

  it('turning sync off drops reports that are still queued', async () => {
    const gate = deferred()
    port.resolveGate = gate.promise
    const target = reporter({ netease: true, bili: true })
    // 第一条 B 站心跳卡在目标解析上，后面的上报都还在排队
    play(target, bili(), 20_000)
    target.onPlayerState(netease(1), true, 0)
    play(target, netease(1), 60_000)
    target.onPlayerState(null, false, 0)

    target.updateFlags({ netease: false, bili: true, server: false })
    target.close()
    gate.resolve()
    await target.idle()

    expect(port.scrobbles).toEqual([])
    expect(port.biliReports).toEqual([])
  })

  it('turning bilibili off while its target is resolving skips the heartbeat', async () => {
    const gate = deferred()
    port.resolveGate = gate.promise
    const target = reporter({ netease: true, bili: true })
    play(target, bili(), 20_000)

    target.updateFlags({ netease: true, bili: false, server: false })
    gate.resolve()
    await target.idle()

    expect(port.biliResolutions).toBe(1)
    expect(port.biliReports).toEqual([])
  })

  it('turning netease off and on again does not revive scrobbles queued before it was off', async () => {
    const gate = deferred()
    port.resolveGate = gate.promise
    const target = reporter({ netease: true, bili: true })
    // B 站心跳卡在目标解析上，网易云的打卡排在它后面
    play(target, bili(), 20_000)
    target.onPlayerState(netease(1), true, 0)
    play(target, netease(1), 60_000)
    target.onPlayerState(null, false, 0)

    target.updateFlags({ netease: false, bili: true, server: false })
    target.updateFlags({ netease: true, bili: true, server: false })
    gate.resolve()
    await target.idle()
    expect(port.scrobbles).toEqual([])
    expect(port.biliReports.length).toBeGreaterThan(0)

    // 重新开启后的收听照常上报
    play(target, netease(2), 40_000)
    target.onPlayerState(null, false, 0)
    await target.idle()
    expect(scrobbled()).toEqual([[2, 40]])
  })

  it('an account change drops the listening and the queued reports of the previous account', async () => {
    const gate = deferred()
    port.scrobbleGate = gate.promise
    const target = reporter({ netease: true })
    play(target, netease(1), 40_000)
    // 第一条打卡已经发出、卡在网络上，第二条还在排队
    target.onPlayerState(netease(2), true, 0)
    await settle()
    elapsed += 50_000
    target.onPlayerState(netease(2), true, 50_000)
    target.onPlayerState(netease(3), true, 0)
    elapsed += 25_000
    target.onPlayerState(netease(3), true, 25_000)

    target.resetAccount('netease')
    // 换号前听的 25 秒不算，新账号从这一刻开始计时
    target.onPlayerState(netease(3), true, 25_000)
    elapsed += 35_000
    target.onPlayerState(netease(3), true, 60_000)
    target.onPlayerState(null, false, 0)
    gate.resolve()
    await target.idle()

    expect(scrobbled()).toEqual([[1, 40], [3, 35]])
    // 旧账号的会话作废，换号后的打卡只带新会话，后端不会拿新账号的凭据补发旧收听
    expect(port.reportSessions).toEqual([1, 2])
    expect(port.ended).toEqual([['netease', 1]])
  })

  it('an account change while a bili target is resolving skips the heartbeat', async () => {
    const gate = deferred()
    port.resolveGate = gate.promise
    const target = reporter({ bili: true })
    play(target, bili(), 20_000)

    target.resetAccount('bili')
    gate.resolve()
    await target.idle()

    expect(port.biliResolutions).toBe(1)
    expect(port.biliReports).toEqual([])
    expect(port.ended).toEqual([['bili', 1]])
    expect(port.begun).toEqual(['bili', 'bili'])
  })

  it('closing the reporter abandons a report that is waiting on the network', async () => {
    const gate = deferred()
    port.resolveGate = gate.promise
    const target = reporter({ bili: true })
    play(target, bili(), 20_000)

    target.close()
    target.updateFlags({ netease: false, bili: true, server: false })
    gate.resolve()
    await target.idle()

    expect(port.biliReports).toEqual([])
  })

  it('keeps the page until a finished song has been reported', async () => {
    const gate = deferred()
    port.scrobbleGate = gate.promise
    const target = reporter({ netease: true })
    play(target, netease(1), 40_000)
    expect(hasPageWork()).toBe(false)
    target.onPlayerState(netease(2), true, 0)
    expect(hasPageWork()).toBe(true)
    gate.resolve()
    await target.idle()
    expect(hasPageWork()).toBe(false)
  })

  it('closing while a scrobble is in flight ends its session so the backend abandons the remaining uploads', async () => {
    const gate = deferred()
    port.scrobbleGate = gate.promise
    const target = reporter({ netease: true })
    play(target, netease(1), 40_000)
    target.onPlayerState(netease(2), true, 0)
    await settle()
    expect(port.scrobbles).toHaveLength(1)
    expect(port.reportSessions).toEqual([1])

    target.close()
    await settle()
    expect(port.ended).toEqual([['netease', 1]])
    gate.resolve()
    await target.idle()
  })

  it('closing ends each open session once and sends nothing else', async () => {
    const target = reporter({ netease: true })
    play(target, netease(1), 40_000)
    target.onPlayerState(netease(2), true, 0)
    await target.idle()

    target.close()
    target.close()
    await settle()
    expect(port.ended).toEqual([['netease', 1]])
    expect(port.scrobbles).toHaveLength(1)
  })

  it('a platform without a signed-in account never sends reports', async () => {
    port.signedIn = false
    const target = reporter({ netease: true, bili: true })
    play(target, netease(1), 40_000)
    target.onPlayerState(bili(), true, 0)
    play(target, bili(), 20_000)
    target.onPlayerState(null, false, 0)
    await target.idle()

    expect(port.scrobbles).toEqual([])
    expect(port.biliReports).toEqual([])
    target.close()
    await settle()
    expect(port.ended).toEqual([])
  })

  it('turning a platform back on opens a new session for the reports timed after it', async () => {
    const target = reporter({ netease: true })
    play(target, netease(1), 40_000)
    target.onPlayerState(netease(2), true, 0)
    await target.idle()

    target.updateFlags({ netease: false, bili: false, server: false })
    target.updateFlags({ netease: true, bili: false, server: false })
    play(target, netease(3), 40_000)
    target.onPlayerState(null, false, 0)
    await target.idle()

    expect(scrobbled()).toEqual([[1, 40], [3, 40]])
    expect(port.reportSessions).toEqual([1, 2])
    expect(port.ended).toEqual([['netease', 1]])
  })

  it('hands the listening of the current song across a released page', async () => {
    const before = reporter({ netease: true })
    play(before, netease(1), 20_000)
    const carried = before.listenedMs()
    expect(carried).toBe(20_000)
    before.close()
    expect(before.listenedMs()).toBeNull()

    // 重建的页面从释放时的位置接着走，托盘里又听了 15 秒
    const after = reporter({ netease: true })
    after.onPlayerState(netease(1), true, 35_000)
    after.resumeListening(carried! + 15_000)
    elapsed += 5_000
    after.onPlayerState(netease(1), true, 40_000)
    after.onPlayerState(netease(2), true, 0)
    await after.idle()

    expect(scrobbled()).toEqual([[1, 40]])
  })

  it('keeps the start time across a released page even when playback was paused', async () => {
    const before = reporter({ server: true })
    const startedAt = WALL_CLOCK_MS + elapsed
    play(before, serverSong('first'), 40_000)
    before.onPlayerState(serverSong('first'), false, 40_000)
    const [listened, started] = [before.listenedMs(), before.startedAtMs()]
    expect([listened, started]).toEqual([40_000, startedAt])
    before.close()
    expect(before.startedAtMs()).toBeNull()

    // 在托盘里停了十分钟才接着放
    elapsed += 600_000
    const after = reporter({ server: true })
    after.onPlayerState(serverSong('first'), true, 40_000)
    after.resumeListening(listened!, started)
    elapsed += 20_000
    after.onPlayerState(serverSong('first'), true, 60_000)
    after.onPlayerState(serverSong('second'), true, 0)
    await after.idle()

    expect(port.serverScrobbles).toEqual([[serverSong('first').id, startedAt]])
  })

  it('has nothing to hand over while every platform is off', () => {
    const target = reporter({})
    target.resumeListening(60_000)
    expect(target.listenedMs()).toBeNull()
  })

  it('hands over only the lane of the platform the song reports to', async () => {
    const before = reporter({ bili: true })
    play(before, netease(1), 40_000)
    // 网易云同步中途才开启，它的计时线从开启时算起
    before.updateFlags({ netease: true, bili: true, server: false })
    before.onPlayerState(netease(1), true, 40_000)
    elapsed += 1_000
    before.onPlayerState(netease(1), true, 41_000)
    expect(before.listenedMs()).toBe(1_000)

    const after = reporter({ netease: true, bili: true })
    after.onPlayerState(netease(1), true, 41_000)
    after.resumeListening(1_000)
    elapsed += 5_000
    after.onPlayerState(netease(1), true, 46_000)
    after.onPlayerState(netease(2), true, 0)
    await after.idle()
    // 只听了 7 秒，不满足网易云的 30 秒门槛
    expect(port.scrobbles).toEqual([])
  })

  it('has nothing to hand over for a song of a platform that is off', () => {
    const neteaseOnly = reporter({ netease: true })
    play(neteaseOnly, bili(), 20_000)
    expect(neteaseOnly.listenedMs()).toBeNull()
  })

  it('listening before a platform is enabled is not reported after enabling it', async () => {
    const target = reporter({ bili: true })
    play(target, netease(1), 90_000)

    target.updateFlags({ netease: true, bili: true, server: false })
    target.onPlayerState(netease(1), true, 90_000)
    elapsed += 5_000
    target.onPlayerState(netease(1), true, 95_000)
    target.onPlayerState(netease(2), true, 0)
    await target.idle()

    expect(port.scrobbles).toEqual([])
  })

  it('a new video paired with the previous track position is not marked as finished', async () => {
    const target = reporter({ bili: true })
    play(target, netease(1), 39_000)
    const next = bili(40_000)
    target.onPlayerState(next, true, 39_000)
    target.onPlayerState(next, false, 39_000)
    elapsed += 200
    target.onPlayerState(next, false, 0)
    target.onPlayerState(next, true, 0)
    elapsed += 16_000
    target.onPlayerState(next, true, 16_000)
    await target.idle()

    expect(biliSeconds()).toEqual([16])
  })

  it('failed reports are only logged and the queue keeps going', async () => {
    let calls = 0
    port.scrobbleNetease = async request => {
      calls++
      if (calls === 1) throw new Error('NetEase client log not accepted: code=200')
      port.scrobbles.push(request)
    }
    const target = reporter({ netease: true })
    play(target, netease(1), 40_000)
    play(target, netease(2), 40_000)
    target.onPlayerState(null, false, 0)
    await target.idle()

    expect(calls).toBe(2)
    expect(scrobbled()).toEqual([[2, 40]])
  })

  it('a backlog keeps only the newest sixty four reports', async () => {
    const gate = deferred()
    port.resolveGate = gate.promise
    const target = reporter({ netease: true, bili: true })
    play(target, bili(), 20_000)
    for (let id = 1; id <= 70; id++) play(target, netease(id), 31_000)
    target.onPlayerState(null, false, 0)

    gate.resolve()
    await target.idle()

    expect(port.biliReports).toHaveLength(1)
    expect(port.scrobbles).toHaveLength(64)
    expect(port.scrobbles[0]!.songId).toBe(7)
    expect(port.scrobbles.at(-1)!.songId).toBe(70)
  })

  it('bili targets are resolved once per song and kept for the thirty two most recent songs', async () => {
    const target = reporter({ bili: true })
    const video = (id: number): TrackInfo => ({ ...bili(), id: `bilibili:BV1${String(id).padStart(9, '0')}` })
    // 每首等队列发完再播下一首，只看缓存，不受队列容量影响
    for (const id of [...Array.from({ length: 33 }, (_, index) => index), 32, 0]) {
      play(target, video(id), 16_000)
      await target.idle()
    }

    // 第 33 首把最早的一首挤出缓存，再播它时要重新解析
    expect(port.biliResolutions).toBe(34)
  })

  it('netease policy accepts a finished short song only when half of it was heard', () => {
    const shortSong = netease(1, 40_000)

    expect(shouldScrobble(finishedEvent(shortSong, 20_000, true))).toBe(true)
    expect(shouldScrobble(finishedEvent(shortSong, 19_000, true))).toBe(false)
    expect(shouldScrobble(finishedEvent(shortSong, 25_000, false))).toBe(false)
    expect(shouldScrobble({ kind: 'heartbeat', song: shortSong, positionMs: 0, listenedMs: 60_000 })).toBe(false)
  })

  it('platform target follows the song source rather than the audio fallback', () => {
    expect(platformPlayHistoryTarget(netease(7))).toEqual({ platform: 'netease', songId: 7 })
    expect(platformPlayHistoryTarget(bili())).toEqual({ platform: 'bili' })
    expect(platformPlayHistoryTarget({ ...netease(7), id: 'local:/music/a.flac', source: 'local', album: 'Local' })).toBeNull()
    expect(biliPlayedSeconds(finishedEvent(bili(), 1, true))).toBe(-1)
  })
})

describe('bili play history target', () => {
  it('direct target needs an explicit aid and cid', () => {
    expect(directBiliPlayHistoryTarget(bili())).toEqual(TARGET)
    expect(directBiliPlayHistoryTarget({ ...bili(), syncPayload: { subAudioId: '279786' } })).toBeNull()
    expect(directBiliPlayHistoryTarget({ ...bili(), syncPayload: { audioId: 'BV17x411w7KC', subAudioId: '279786' } })).toBeNull()
  })

  it('other songs are resolved by the playback ids without guessing an aid', async () => {
    const requests: unknown[] = []
    const remote = async (ids: unknown) => {
      requests.push(ids)
      return { aid: null, bvid: 'BV17x411w7KC', cid: 279786 }
    }
    const native: TrackInfo = { ...bili(), id: 'bilibili:BV17x411w7KC:279786', album: 'Bilibili', syncPayload: undefined }

    expect(await resolveBiliPlayHistoryTarget(bili(), remote)).toEqual(TARGET)
    expect(requests).toEqual([])
    expect(await resolveBiliPlayHistoryTarget(native, remote)).toEqual({ aid: null, bvid: 'BV17x411w7KC', cid: 279786 })
    expect(requests).toEqual([{ bvid: 'BV17x411w7KC', avid: null, cid: 279786 }])
    expect(await resolveBiliPlayHistoryTarget({ ...netease(1), source: 'netease' }, remote)).toBeNull()
  })
})

describe('watchPlatformPlayHistory', () => {
  beforeEach(() => {
    elapsed = 0
    port = new FakePort()
  })

  it('only follows the player while a switch is on and drops pending reports when both turn off', async () => {
    const flags = reactive<PlayHistorySyncFlags>({ netease: false, bili: false, server: false })
    const player = reactive<{ track: TrackInfo | null; playing: boolean; positionMs: number }>({ track: null, playing: false, positionMs: 0 })
    const created: PlatformPlayHistoryReporter[] = []
    const stop = watchPlatformPlayHistory(
      { flags: () => flags, player: () => player },
      () => {
        const next = reporter({})
        created.push(next)
        return next
      },
    )

    player.track = netease(1)
    player.playing = true
    await nextTick()
    expect(created).toHaveLength(0)

    flags.netease = true
    await nextTick()
    expect(created).toHaveLength(1)
    elapsed += 40_000
    player.positionMs = 40_000
    await nextTick()
    player.track = netease(2)
    player.positionMs = 0
    await nextTick()
    await created[0]!.idle()
    expect(scrobbled()).toEqual([[1, 40]])

    flags.netease = false
    await nextTick()
    elapsed += 60_000
    player.track = netease(3)
    await nextTick()
    expect(scrobbled()).toEqual([[1, 40]])

    flags.bili = true
    await nextTick()
    expect(created).toHaveLength(2)
    stop()
    player.track = bili()
    await nextTick()
    expect(port.biliResolutions).toBe(0)
  })

  it('an account change restarts timing from the current song position', async () => {
    const flags = reactive<PlayHistorySyncFlags>({ netease: true, bili: false, server: false })
    const player = reactive<{ track: TrackInfo | null; playing: boolean; positionMs: number }>({ track: netease(1), playing: true, positionMs: 0 })
    const created: PlatformPlayHistoryReporter[] = []
    let notify: ((platform: PlayHistoryPlatform) => void) | null = null
    let unsubscribed = false
    const stop = watchPlatformPlayHistory(
      {
        flags: () => flags,
        player: () => player,
        accountChanges: listener => {
          notify = listener
          return () => { unsubscribed = true }
        },
      },
      () => {
        const next = reporter({})
        created.push(next)
        return next
      },
    )

    elapsed += 40_000
    player.positionMs = 40_000
    await nextTick()
    notify!('netease')
    elapsed += 10_000
    player.positionMs = 50_000
    await nextTick()
    player.track = netease(2)
    player.positionMs = 0
    await nextTick()
    await created[0]!.idle()
    // 换号后这首只听了 10 秒，不够一次打卡；换号前的 40 秒也不能算到新账号上
    expect(port.scrobbles).toEqual([])

    stop()
    expect(unsubscribed).toBe(true)
  })
})
