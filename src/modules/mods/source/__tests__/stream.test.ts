import { beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '../../__tests__/fixtures'

const api = vi.hoisted(() => ({ markModMedia: vi.fn() }))
vi.mock('../../api', () => api)

import { readRefusal, readNotice } from '../answers'
import { commonLevel, levelsOf, preferredQuality } from '../levels'
import { describeRejected, NoAddress, PlaylistOnly, readStream, rememberGiven } from '../stream'

const mod = modOf({ id: 'com.example.music', allowed: ['network', 'source', 'account'], hosts: ['media.example.com'] })
const reading = { wanted: commonLevel(preferredQuality('exhigh')), cacheKey: (key: string) => `k-${key}` }
const read = (answer: unknown, over = {}) => readStream(mod, answer, { ...reading, ...over })

beforeEach(() => {
  api.markModMedia.mockReset().mockImplementation(async (id: string, urls: string[]) => urls.map(url => `${url}#neri-mod=${id}`))
})

describe('playback answers', () => {
  it('accepts a bare address', async () => {
    const stream = await read('https://media.example.com/a.mp3')
    expect(stream).toMatchObject({
      urls: ['https://media.example.com/a.mp3#neri-mod=com.example.music'], quality: 'exhigh', cacheKey: 'k-exhigh', sourceName: 'Test', preview: null,
    })
  })

  it('reads the quality really given, headers and a preview', async () => {
    const stream = await read({
      url: 'https://media.example.com/a', urls: ['https://media.example.com/a', 'https://media.example.com/b'],
      quality: 'standard', durationMs: 1000.7, headers: { Referer: 'x', bad: {} }, preview: { startMs: 5, endMs: 10 }, notice: '只有一段',
    })
    expect(stream).toMatchObject({ quality: 'standard', cacheKey: 'k-standard', durationMs: 1000, preview: { startMs: 5, endMs: 10 }, notice: '只有一段' })
    expect(api.markModMedia).toHaveBeenCalledWith('com.example.music', ['https://media.example.com/a', 'https://media.example.com/b'], { Referer: 'x' })
  })

  it('refuses playlists, foreign hosts and empty answers', async () => {
    await expect(read({ url: 'https://media.example.com/a.m3u8?x=1' })).rejects.toBeInstanceOf(PlaylistOnly)
    await expect(read({})).rejects.toBeInstanceOf(NoAddress)
    await expect(read('https://other.example.org/a.mp3')).rejects.toThrow('not allowed to reach other.example.org')
    await expect(read('https://server.invalid/a.mp3')).rejects.toThrow('reserved host')
    await expect(read('file:///etc/passwd')).rejects.toThrow()
  })

  it('offers the named levels of the source', async () => {
    const levels = levelsOf({ qualities: ['standard', 'gold'], levels: [{ id: 'gold', title: '金标', detail: '', like: 'lossless' }] } as never)
    const stream = await read({ url: 'https://media.example.com/a', quality: 'gold' }, { levels })
    expect(stream).toMatchObject({ quality: 'mod:gold', qualityTitle: '金标' })
    expect(stream.choices.map(choice => choice.key)).toEqual(['standard', 'mod:gold'])
  })

  it('tells a mod only about its own dead addresses', async () => {
    rememberGiven(await read('https://media.example.com/dead'))
    const dead = { url: 'https://media.example.com/dead#neri-mod=com.example.music', status: 403 }
    expect(describeRejected('com.example.music', dead)).toEqual({ url: 'https://media.example.com/dead', status: 403 })
    expect(describeRejected('com.example.other', dead)).toBeNull()
    expect(describeRejected('com.example.music', null)).toBeNull()
  })

  it('keeps only the file facts that make sense', async () => {
    const url = 'https://media.example.com/a'
    const md5 = 'AB'.repeat(16)
    expect((await read({ url, fileId: ' f1 ', md5, size: 12.9, expiresInMs: 60_000, codec: 'flac', bitrateKbps: 900, mimeType: 'audio/flac' })))
      .toMatchObject({ file: { id: ' f1 ', md5: md5.toLowerCase(), size: 12, expiresInMs: 60_000 }, format: { codec: 'flac', bitrateKbps: 900 }, mimeType: 'audio/flac' })
    const wrong = await read({ url, fileId: 'x'.repeat(201), md5: 'zz', size: -1, expiresInMs: 0, bitrateKbps: 'fast', mimeType: 'text/html', durationMs: -5 })
    expect(wrong).toMatchObject({ file: { id: null, md5: null, size: null, expiresInMs: null }, format: { bitrateKbps: null }, mimeType: null, durationMs: 0 })
    expect((await read({ url, fileId: '  ' })).file.id).toBeNull()
  })

  it('gives up when one address is not allowed', async () => {
    api.markModMedia.mockResolvedValue([])
    await expect(read('https://media.example.com/a')).rejects.toThrow('allowed list')
  })
})

describe('refusals', () => {
  it('reads the reason, message and a login button', () => {
    const signsIn = modOf({ allowed: ['source', 'account'], contributions: { source: { login: { ways: [] } } as never } })
    const refusal = readRefusal(signsIn, { refused: { reason: 'login', message: ' 请登录 ', tryLower: true } })
    expect(refusal).toMatchObject({ reason: 'login', userMessage: '请登录', action: { login: true }, tryLower: true })
    expect(readRefusal(mod, { refused: { reason: '不 行' } })).toMatchObject({ reason: 'unavailable', action: null })
    expect(readRefusal(mod, { url: 'x' })).toBeNull()
  })

  it('drops buttons that lead nowhere', () => {
    expect(readNotice(mod, { text: 'a', action: { title: 'b', page: 'gone' } })).toEqual({ text: 'a', action: null })
    expect(readNotice(mod, { text: 'a', action: { title: 'b', url: 'https://example.com/' } }).action).toMatchObject({ url: 'https://example.com/' })
    expect(readNotice(mod, { text: 'a', action: { title: 'b', url: 'javascript:alert(1)' } }).action).toBeNull()
    expect(readNotice(mod, { text: 'a', action: { title: 'b', login: true } }).action).toBeNull()
    expect(readNotice(mod, { text: 'a', action: { title: 'b' } }).action).toBeNull()
  })

  it('opens a page of the mod with its parameters', () => {
    const paged = modOf({ allowed: ['ui.page'], contributions: { pages: [{ id: 'vip' }] as never } })
    const button = (params: unknown) => readNotice(paged, { text: 'a', action: { title: '开通', page: 'vip', params } }).action
    expect(button({ from: 'play' })).toEqual({ modId: 'com.example.test', title: '开通', page: 'vip', params: { from: 'play' } })
    expect([button('text'), button({ long: 'x'.repeat(5_000) })]).toEqual(Array(2).fill({ modId: 'com.example.test', title: '开通', page: 'vip' }))
  })
})
