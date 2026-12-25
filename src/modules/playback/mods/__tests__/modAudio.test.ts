import { beforeEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => false }))

import { ModFailure } from '@/modules/mods/failure'
import { modTrackId } from '@/modules/mods/songRef'
import type { TrackInfo } from '@/types/track'
import { SongRefused } from '@/modules/mods/source/answers'
import { NoAddress, PlaylistOnly, type ModStream } from '@/modules/mods/source/stream'
import {
  modPlaybackFailure, modPlaybackSource, rejectModStream, setModAudioPort, SourceGone, withModReplacement, type ModAudioPort,
} from '../modAudio'
import { askAboutPreview, isDecided, recoverWithMods } from '../modDecisions'
import { modFailureText, PlaybackFailure } from '../../playbackFailure'
import {
  modCacheFallbacks, playbackCacheReadCandidates, playbackPrefetchCacheId, PlaybackUrlResolver, playbackUrlResolver, resolveDownloadSource,
} from '../../playbackSource'

const stream = (over: Partial<ModStream> = {}): ModStream => ({
  modId: 'com.example.music', sourceName: '示例音源', urls: ['https://media.example.com/a#neri-mod=com.example.music'], mimeType: null,
  durationMs: 0, quality: 'exhigh', qualityTitle: null, cacheKey: 'mod-key', preview: null, notice: null, action: null, choices: [],
  file: { id: null, size: null, md5: null, expiresInMs: null }, format: { codec: null, bitrateKbps: null, sampleRateHz: null, bitDepth: null } as never,
  ...over,
})
const port = {
  resolve: vi.fn(), qualityFor: vi.fn(() => 'exhigh'), otherQualities: vi.fn(() => ['standard']), describeQuality: vi.fn(() => null),
  canReplace: vi.fn((_track: TrackInfo, _unavailable: boolean) => false), replace: vi.fn(), revision: vi.fn(() => 'r1'), chooseQuality: vi.fn(), chosenSettings: vi.fn((_track, settings) => settings),
  forgetQuality: vi.fn(), limited: vi.fn(), recover: vi.fn(),
}
const settings = { neteaseQuality: 'exhigh', qqMusicQuality: 'standard', biliQuality: 'high', youtubeQuality: 'high' }
const song = { id: modTrackId('com.example.music', 's1')!, title: 'a', artist: 'b', album: '', durationMs: 1, coverUrl: '', audioUrl: '', source: 'mod' }
const netease = { ...song, id: 'netease:1', source: 'netease' }

beforeEach(() => {
  vi.clearAllMocks()
  port.canReplace.mockReturnValue(false)
  port.limited.mockResolvedValue(null)
  port.recover.mockResolvedValue(null)
  setModAudioPort(port as unknown as ModAudioPort)
})

const resolver = () => new PlaybackUrlResolver()

describe('songs of a mod', () => {
  it('are resolved by the mod and told about the rejected address once', async () => {
    port.resolve.mockResolvedValue(stream())
    rejectModStream(song, 'https://media.example.com/old', new Error('HTTP 403 Forbidden'))
    const result = await resolver().resolve(song, settings, { purpose: 'refresh', forceRefresh: true })
    expect(result).toMatchObject({ type: 'success', source: 'mod', cacheKey: 'mod-key', audioInfo: { sourceName: '示例音源' } })
    expect(port.resolve).toHaveBeenLastCalledWith(song, 'exhigh', { reason: 'refresh', rejected: { url: 'https://media.example.com/old', status: 403 } })
    await resolver().resolve(song, settings, { forceRefresh: true })
    expect(port.resolve).toHaveBeenLastCalledWith(song, 'exhigh', { reason: 'play', rejected: null })
  })

  it('carry the refusal and its button to the failure', async () => {
    port.resolve.mockRejectedValue(new SongRefused('vip', '需要会员', { modId: 'com.example.music', title: '开通', url: 'https://example.com' }))
    const result = await resolver().resolve(song, settings, { retryCount: 0 })
    expect(result).toMatchObject({
      type: 'failure', reason: 'mod_refused', failureKind: 'definitive', message: '需要会员', details: { limit: { kind: 'refused', reason: 'vip' } },
    })
    expect(port.resolve).toHaveBeenCalledTimes(1)
  })

  it('cannot play without the mod', async () => {
    setModAudioPort(null)
    expect(await resolver().resolve(song, settings, { retryCount: 0 })).toMatchObject({ type: 'failure', reason: 'mod_unavailable' })
  })

  it('have cache keys of their own', () => {
    expect(playbackCacheReadCandidates(song, settings)[0].cacheKey).toMatch(/^mod-[0-9a-f]{32}-exhigh$/)
    expect(modCacheFallbacks(song, settings)[0].cacheKey).toMatch(/-standard$/)
    expect(modCacheFallbacks(netease, settings)).toEqual([])
    expect(playbackPrefetchCacheId(song, settings)).toContain('|mods:r1')
    expect(playbackPrefetchCacheId(netease, settings)).not.toContain('mods:')
  })

  it('explain why they do not play', () => {
    const reason = (error: unknown) => modPlaybackFailure(error).reason
    expect([
      new SourceGone(), new PlaylistOnly(), new NoAddress(), new ModFailure('x', 'network'), new Error('x'),
      new SongRefused('login', null, { modId: 'm', title: null, login: true }),
    ].map(reason)).toEqual(['mod_unavailable', 'mod_playlist', 'no_play_url', 'mod_network', 'mod_failed', 'mod_sign_in'])
    const known = new PlaybackFailure('no_play_url', 'x')
    expect(modPlaybackFailure(known)).toBe(known)
    expect(modPlaybackFailure('text')).toMatchObject({ reason: 'mod_failed', message: 'text' })
    const t = (key: string) => key
    expect(modFailureText('mod_refused', '需要会员', t)).toBe('需要会员')
    expect(modFailureText('mod_refused', '', t)).toBe('mods.play_refused')
    expect(modFailureText('url_error', '', t)).toBeNull()
  })
})

describe('what the player gets', () => {
  it('has everything the mod said about the file', () => {
    const full = modPlaybackSource(stream({
      urls: ['https://a.example/1', 'https://a.example/2'], mimeType: 'audio/flac', durationMs: 9_000, qualityTitle: '无损',
      choices: [{ key: 'exhigh', title: null, detail: null }, { key: 'mod:gold', title: '金标', detail: '24bit' }],
      file: { id: 'f', size: 10, md5: 'm', expiresInMs: 5 }, format: { codec: 'flac', bitrateKbps: 900, sampleRateHz: 48_000, bitDepth: 24 },
    }))
    expect(full).toMatchObject({
      url: 'https://a.example/1', candidateUrls: ['https://a.example/2'], durationMs: 9_000, isPreview: false, expectedContentLength: 10,
      expectedContentMd5: 'm', expiresInMs: 5, bitrate: 900, codec: 'flac',
      audioInfo: { qualityLabel: '无损', qualityOptions: [{ key: 'exhigh', label: 'exhigh' }, { key: 'mod:gold', label: '金标', detail: '24bit' }] },
    })
    expect([full.limit, full.notice]).toEqual([undefined, undefined])
  })

  it('does not take the length of a preview for the length of the song', () => {
    const preview = modPlaybackSource(stream({ durationMs: 30_000, preview: { startMs: 0, endMs: 30_000 }, notice: '只有一段' }))
    expect(preview).toMatchObject({ isPreview: true, limit: { kind: 'preview', message: '只有一段' }, notice: { text: '只有一段', action: null } })
    expect(preview.durationMs).toBeUndefined()
  })

  it('remembers only the latest rejected addresses', async () => {
    port.resolve.mockResolvedValue(stream())
    const other = (index: number) => ({ ...song, id: modTrackId('com.example.music', `old${index}`)! })
    for (let index = 0; index < 17; index++) rejectModStream(other(index), `https://a.example/${index}`, 'decode')
    await resolver().resolve(other(0), settings, { forceRefresh: true })
    expect(port.resolve.mock.lastCall?.[2].rejected).toBeNull()
    await resolver().resolve(other(16), settings, { forceRefresh: true })
    expect(port.resolve.mock.lastCall?.[2].rejected).toEqual({ url: 'https://a.example/16', status: null })
  })
})

describe('downloading a song', () => {
  const failing = (answer: unknown) => {
    vi.spyOn(playbackUrlResolver, 'resolve').mockResolvedValue(answer as never)
    return resolveDownloadSource(song, settings).catch(given => given)
  }

  it('keeps what the mod said when it does not work', async () => {
    expect(await failing({ type: 'failure', reason: 'mod_refused', message: '需要会员' })).toMatchObject({ reason: 'mod_refused', message: '需要会员' })
    const plain = await failing({ type: 'failure', reason: 'url_error', message: 'x' })
    expect([plain instanceof PlaybackFailure, plain.message]).toEqual([false, 'x'])
    expect((await failing({ type: 'requires_login' })).message).toBe('No downloadable stream')
  })

  it('never saves a preview', async () => {
    const preview = stream({ preview: { startMs: 0, endMs: 1 }, notice: '只有一段' })
    expect(await failing(modPlaybackSource(preview))).toMatchObject({ reason: 'mod_preview', message: '只有一段' })
    expect(await failing({ ...modPlaybackSource(preview), source: 'netease' })).not.toBeInstanceOf(PlaybackFailure)
    vi.restoreAllMocks()
  })
})

describe('replacing the source of a platform song', () => {
  const failure = { type: 'failure', reason: 'x' } as never
  const ask = (whole: boolean, first: boolean | undefined, platform: () => Promise<never>, rescue = async () => null) =>
    withModReplacement(netease, { settings, whole, first, isActive: () => true, rescue }, platform)

  it('does not take a preview for a download', async () => {
    port.canReplace.mockReturnValue(true)
    port.replace.mockResolvedValue(stream({ preview: {} }))
    const good = { type: 'success', url: 'platform' } as never
    expect(await ask(true, undefined, async () => good)).toBe(good)
    expect(await ask(false, undefined, async () => good)).toMatchObject({ source: 'mod', isPreview: true })
    expect(await ask(false, false, async () => good)).toBe(good)
  })

  it('keeps the reason of the platform when the mods have nothing', async () => {
    const found = modPlaybackSource(stream())
    expect(await ask(false, false, async () => failure)).toBe(failure)
    expect(await ask(false, false, async () => failure, async () => found as never)).toBe(found)
    const login = { type: 'requires_login' } as never
    expect(await ask(false, false, async () => login)).toBe(login)
    port.canReplace.mockReturnValue(true)
    port.replace.mockRejectedValue(new Error('down'))
    expect(await ask(false, true, async () => failure)).toBe(failure)
  })

  it('leaves the platform alone when no mod can help', async () => {
    invoke.mockResolvedValue({ status: 'success', url: 'https://m.music.126.net/a.mp3' })
    await resolver().resolve(netease, settings, { retryCount: 0 })
    expect(port.replace).not.toHaveBeenCalled()
  })

  it('asks the mods first when the user wants that', async () => {
    port.canReplace.mockReturnValue(true)
    port.replace.mockResolvedValue(stream())
    expect(await resolver().resolve(netease, settings, { retryCount: 0 })).toMatchObject({ source: 'mod', cacheKey: 'mod-key' })
    expect(port.replace).toHaveBeenCalledWith(netease, 'exhigh', false)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('asks them once after the platform failed', async () => {
    port.canReplace.mockImplementation((_track, unavailable) => unavailable)
    port.replace.mockResolvedValue(null)
    invoke.mockRejectedValue(new Error('no url'))
    const result = await resolver().resolve(netease, settings, { retryCount: 0 })
    expect(result.type).toBe('failure')
    expect(port.replace).toHaveBeenCalledTimes(1)
    expect(port.replace).toHaveBeenCalledWith(netease, 'exhigh', true)
  })
})

describe('what a mod decides when a song does not play', () => {
  const failing = (times: number, error: Error) => {
    let left = times
    return vi.fn(async () => {
      if (left > 0) { left -= 1; throw error }
      return 'loaded'
    })
  }
  const run = (load: (again: boolean) => Promise<string>) => recoverWithMods(song, () => true, load)

  it('changes nothing without an answer', async () => {
    const error = new Error('decode')
    await expect(run(failing(1, error))).rejects.toBe(error)
    expect(port.recover).toHaveBeenCalledWith(song, 'playback', 1)
  })

  it('tries again at most three times', async () => {
    port.recover.mockResolvedValue('retry')
    const load = failing(2, new PlaybackFailure('no_play_url', 'x'))
    expect(await run(load)).toBe('loaded')
    expect(load.mock.calls).toEqual([[false], [true], [true]])
    const endless = failing(99, new PlaybackFailure('requires_login', 'x'))
    await expect(run(endless)).rejects.toThrow('x')
    expect(endless).toHaveBeenCalledTimes(4)
    expect(port.recover).toHaveBeenLastCalledWith(song, 'login', 4)
  })

  it('stops asking once another song plays', async () => {
    const load = failing(9, new Error('decode'))
    expect(await recoverWithMods(song, () => false, load)).toBeNull()
    expect(port.recover).not.toHaveBeenCalled()
    let current = true
    port.recover.mockImplementation(async () => { current = false; return 'retry' })
    expect(await recoverWithMods(song, () => current, load)).toBeNull()
    expect(load).toHaveBeenCalledTimes(2)
  })

  it('passes skip and stop on', async () => {
    port.recover.mockResolvedValue('stop')
    const error = await run(failing(1, new Error('decode'))).catch(given => given)
    expect(error).toMatchObject({ reason: 'stream_error', message: 'decode', details: { decision: 'stop' } })
    expect(isDecided(error)).toBe(true)
  })

  it('asks about a refusal before anything else', async () => {
    port.limited.mockResolvedValue('skip')
    const limit = { kind: 'refused' as const, reason: 'vip', message: null, preview: null }
    const error = await run(failing(1, new PlaybackFailure('mod_refused', '', 'definitive', { limit }))).catch(given => given)
    expect(error.details).toMatchObject({ decision: 'skip', quiet: true })
    expect(port.recover).not.toHaveBeenCalled()
  })

  it('may skip a preview', async () => {
    const preview = { notice: { text: '只有一段', action: null } } as never
    await askAboutPreview(song, preview)
    port.limited.mockResolvedValue('stop')
    await expect(askAboutPreview(song, preview)).rejects.toMatchObject({ reason: 'mod_preview', message: '只有一段', details: { decision: 'stop' } })
  })
})
