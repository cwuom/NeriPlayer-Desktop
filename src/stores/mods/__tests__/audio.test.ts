// 取播放地址、换音源、歌词：除了后端都是真的
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { EXPIRED } from '@/modules/mods/failure'
import { setHookSubscribers } from '@/modules/mods/hooks'
import { lxTrackId } from '@/modules/mods/lx/platforms'
import { modTrackId } from '@/modules/mods/songRef'
import { SongRefused } from '@/modules/mods/source/answers'
import type { InstalledMod, ModSourceSpec } from '@/modules/mods/types'
import { SourceGone } from '@/modules/playback/mods/modAudio'
import { createInvokeRouter } from '@/stores/__tests__/storeTestUtils'

const mocks = vi.hoisted(() => {
  vi.stubGlobal('localStorage', { getItem: () => null, setItem() {}, removeItem() {} })
  vi.stubGlobal('navigator', { language: 'zh-CN' })
  return { router: null as ReturnType<typeof createInvokeRouter> | null }
})
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const { useModsStore } = await import('..')
const { modAudioPort } = await import('../streams')
const { changeLyrics, fetchModLyrics } = await import('../lyrics')

const ID = 'com.example.a'
const spec = (over: Partial<ModSourceSpec> = {}): ModSourceSpec => ({
  name: '示例', icon: null, qualities: ['standard', 'high', 'lossless'], methods: ['url', 'lyric'], levels: [], kinds: [], tags: [],
  linkHosts: [], login: null, ...over,
})
const source = (over: Partial<ModSourceSpec> = {}, rest: Partial<InstalledMod> = {}): InstalledMod =>
  modOf({ id: ID, allowed: ['source', 'network'], hosts: ['cdn.example'], contributions: { source: spec(over) }, over: rest })
const hooked = (hooks: string[], id = 'com.example.hook'): InstalledMod =>
  modOf({ id, allowed: ['playback.modify', 'lyrics.modify', 'network'], hosts: ['cdn.example'], contributions: { hooks } })
const script = (lxMode: InstalledMod['lxMode'], id = 'lx.one'): InstalledMod => modOf({
  id, allowed: ['source', 'network'], hosts: ['cdn.example'], over: { lxMode },
  contributions: { lxSources: { wy: { name: 'wy', qualities: ['128k', '320k'] } } },
})
const base = { title: '雨停以后', artist: '林间', album: '辑', durationMs: 200_000, coverUrl: '', audioUrl: '' }
const own = (id = '1') => ({ ...base, id: modTrackId(ID, id)!, source: 'mod' })
const netease = (id: string) => ({ ...base, id: `netease:${id}`, source: 'netease' })
const settings = { neteaseQuality: 'exhigh', qqMusicQuality: 'standard', biliQuality: 'high', youtubeQuality: 'high' }
const play = { reason: 'play', rejected: null } as const

describe('playing through mods', () => {
  let router: ReturnType<typeof createInvokeRouter>
  let answer: (method: string, input: Record<string, unknown>, modId: string) => unknown
  const asked = () => router.callsOf('mod_call').map(({ args }) => ({ method: args?.method, input: JSON.parse(String(args?.input)) as Record<string, unknown> }))

  async function connect(...mods: InstalledMod[]) {
    router.set('mod_connect', () => mods)
    const store = useModsStore()
    await store.connect('zh-CN')
    setHookSubscribers(() => store.running)
  }

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    answer = () => null
    router.on('mod_call', args => JSON.stringify(answer(String(args?.method), JSON.parse(String(args?.input)) as Record<string, unknown>, String(args?.modId)) ?? null))
    router.on('mod_mark_media', args => (args?.urls as string[]).map(url => `${url}#neri-mod=${String(args?.modId)}`))
    router.on('mod_report', () => null)
    router.on('parse_lrc_content', args => String(args?.content).split('\n').filter(Boolean).map((line) => {
      const [, second, text] = /^\[00:(\d+)\.0+\](.*)$/.exec(line)!
      return { startMs: Number(second) * 1_000, durationMs: 1_000, text }
    }))
    setActivePinia(createPinia())
  })

  it('steps down until the source has the song', async () => {
    await connect(source())
    answer = (_, { quality }) => (quality === 'high' ? { url: 'https://cdn.example/1.mp3', durationMs: 9_000 } : null)
    const stream = await modAudioPort.resolve(own(), 'hires', play)
    expect(stream).toMatchObject({ urls: [`https://cdn.example/1.mp3#neri-mod=${ID}`], quality: 'exhigh', durationMs: 9_000, sourceName: 'Test' })
    expect(asked().map(({ input }) => input.quality)).toEqual(['lossless', 'high'])
    expect(asked()[0].input).toMatchObject({ reason: 'play', rejected: null, song: { id: '1', source: ID } })
    await modAudioPort.resolve(own(), 'exhigh', { reason: 'refresh', rejected: { url: stream.urls[0], status: 403 } })
    expect(asked().at(-1)?.input.rejected).toEqual({ url: 'https://cdn.example/1.mp3', status: 403 })
  })

  it('says why a song cannot play', async () => {
    await connect(source({ login: { hint: '', form: true, qr: false, web: null, fields: [] } }))
    answer = () => ({ refused: { reason: 'vip', message: '需要会员' } })
    await expect(modAudioPort.resolve(own(), 'exhigh', play)).rejects.toMatchObject({ reason: 'vip', userMessage: '需要会员' })
    router.set('mod_call', () => { throw JSON.stringify({ code: EXPIRED, message: 'the sign-in has expired, please sign in again' }) })
    await expect(modAudioPort.resolve(own(), 'exhigh', play)).rejects.toBeInstanceOf(Error)
    await expect(modAudioPort.resolve({ ...own(), id: modTrackId('com.example.none', '1')! }, 'exhigh', play)).rejects.toBeInstanceOf(SourceGone)
  })

  it('refuses addresses outside the list of the mod', async () => {
    await connect(source())
    answer = () => 'https://elsewhere.example/1.mp3'
    await expect(modAudioPort.resolve(own(), 'exhigh', play)).rejects.toThrow('not allowed')
    answer = () => 'https://subsonic.invalid/1.mp3'
    await expect(modAudioPort.resolve(own(), 'exhigh', play)).rejects.toThrow('reserved')
    expect(router.callsOf('mod_mark_media')).toEqual([])
  })

  it('uses the step picked for this mod', async () => {
    const levels = [{ id: 'standard', title: '省流', detail: null, like: null }, { id: 'master', title: '母带', detail: '24bit', like: 'hires' }]
    await connect(source({ qualities: ['standard', 'master'], levels }, { quality: 'master' }))
    expect([modAudioPort.qualityFor(own(), 'standard', false), modAudioPort.qualityFor(own(), 'standard', true)]).toEqual(['mod:master', 'standard'])
    expect(modAudioPort.describeQuality(own(), 'mod:master')).toMatchObject({
      qualityLabel: '母带', qualityOptions: [{ key: 'standard', label: '省流' }, { key: 'mod:master', label: '母带', detail: '24bit' }],
    })
    expect(modAudioPort.describeQuality(netease('1'), 'exhigh')).toBeNull()
    expect(modAudioPort.otherQualities(own(), 'mod:master')).toContain('standard')
  })

  it('leaves ordinary songs alone unless something wants them', async () => {
    await connect(source())
    expect([modAudioPort.canReplace(netease('1'), true), modAudioPort.chosenSettings(netease('1'), settings)]).toEqual([false, settings])
    expect([await modAudioPort.limited(netease('1'), { kind: 'refused', reason: 'vip', message: null, preview: null }), await modAudioPort.recover(netease('1'), 'login', 1)])
      .toEqual([null, null])
    await modAudioPort.chooseQuality(netease('1'), settings)
    expect(router.callsOf('mod_call')).toEqual([])
  })

  it('asks a hook before the scripts', async () => {
    await connect(hooked(['playback.resolve']), script('always'))
    answer = method => (method === 'playback.resolve' ? 'https://cdn.example/hook.mp3' : 'https://cdn.example/lx.mp3')
    expect([modAudioPort.canReplace({ ...netease('1'), id: 'youtube:abcdefg', source: 'youtube' }, false), modAudioPort.canReplace(own(), false)]).toEqual([true, false])
    const found = await modAudioPort.replace(netease('11'), settings, false)
    expect(found).toMatchObject({ modId: 'com.example.hook', cacheKey: 'mod-replace-com.example.hook-netease-11-exhigh' })
    answer = method => (method === 'playback.resolve' ? null : 'https://cdn.example/lx.mp3')
    expect(await modAudioPort.replace(netease('12'), { ...settings, neteaseQuality: 'hires' }, false)).toMatchObject({ modId: 'lx.one', quality: 'exhigh' })
    expect(asked().at(-1)).toMatchObject({ method: 'lx.request', input: { source: 'wy', action: 'musicUrl', info: { type: '320k', musicInfo: { songmid: 12 } } } })
  })

  it('asks a hook for the quality the user set for that platform', async () => {
    await connect(hooked(['playback.resolve']))
    const wanted = { neteaseQuality: 'standard', qqMusicQuality: 'lossless', biliQuality: 'hires', youtubeQuality: 'very_high' }
    const of = (source: string, id: string) => ({ ...netease('1'), id: `${source}:${id}`, source })
    for (const track of [netease('1'), of('qq', '003aAYrm3GE0Ac'), of('bilibili', '170001'), of('youtube', 'dQw4w9WgXcQ')]) {
      await modAudioPort.replace(track, wanted, false)
      await modAudioPort.replace(track, wanted, true)
    }
    expect(asked().map(({ input }) => [input.quality, input.reason])).toEqual(
      ['standard', 'lossless', 'hires', 'high'].flatMap(quality => [[quality, 'play'], [quality, 'unavailable']]))
  })

  it('lets a fallback script help only when the platform failed', async () => {
    await connect(script('fallback'))
    expect([modAudioPort.canReplace(netease('1'), false), modAudioPort.canReplace(netease('1'), true)]).toEqual([false, true])
    expect(modAudioPort.canReplace({ ...netease('1'), id: 'bilibili:1', source: 'bilibili' }, true)).toBe(false)
    answer = () => null
    expect(await modAudioPort.replace(netease('21'), settings, true)).toBeNull()
  })

  it('plays songs found through a script only with a script', async () => {
    const found = { ...base, id: lxTrackId({ platform: 'wy', id: { songmid: '31' } })!, source: 'mod' }
    await connect(source())
    await expect(modAudioPort.resolve(found, 'exhigh', play)).rejects.toBeInstanceOf(SourceGone)
    await connect(script('fallback'))
    await expect(modAudioPort.resolve(found, 'exhigh', play)).rejects.toThrow('no address from Test')
    answer = () => 'https://cdn.example/31.mp3'
    expect(await modAudioPort.resolve(found, 'exhigh', play)).toMatchObject({ modId: 'lx.one', quality: 'exhigh' })
  })

  it('reads the answers about quality, previews and failures', async () => {
    await connect(hooked(['playback.quality', 'playback.limited', 'player.recover']))
    answer = method => ({ 'playback.quality': { quality: 'lossless' }, 'playback.limited': 'skip', 'player.recover': { action: 'retry' } })[method]
    await modAudioPort.chooseQuality(netease('1'), settings)
    expect(modAudioPort.chosenSettings(netease('1'), settings).neteaseQuality).toBe('lossless')
    modAudioPort.forgetQuality()
    expect(modAudioPort.chosenSettings(netease('1'), settings)).toBe(settings)
    const limit = { kind: 'preview' as const, reason: null, message: null, preview: { startMs: 5 } }
    expect(await modAudioPort.limited(netease('1'), limit)).toBe('skip')
    expect(asked().at(-1)?.input).toMatchObject({ kind: 'preview', preview: { startMs: 5, endMs: null } })
    expect(await modAudioPort.recover(netease('1'), 'playback', 2)).toBe('retry')
    answer = () => 'explode'
    expect(await modAudioPort.recover(netease('1'), 'playback', 3)).toBeNull()
  })

  it('does not let a late answer about the last song undo the choice for this one', async () => {
    await connect(hooked(['playback.quality']))
    const replies = new Map<string, (quality: string | null) => void>()
    router.set('mod_call', async (args) => {
      const { song } = JSON.parse(String(args?.input)) as { song: { id: string } }
      return JSON.stringify(await new Promise((resolve) => { replies.set(song.id, resolve) }))
    })
    const qualityOf = (id: string) => modAudioPort.chosenSettings(netease(id), settings).neteaseQuality
    const [first, second] = [modAudioPort.chooseQuality(netease('1'), settings), modAudioPort.chooseQuality(netease('2'), settings)]
    await vi.waitFor(() => expect(replies.size).toBe(2))
    replies.get('2')!('lossless')
    await second
    replies.get('1')!('hires')
    await first
    expect([qualityOf('2'), qualityOf('1')]).toEqual(['lossless', 'exhigh'])
    // 还没答完用户就自己换了音质
    const third = modAudioPort.chooseQuality(netease('3'), settings)
    await vi.waitFor(() => expect(replies.size).toBe(3))
    modAudioPort.forgetQuality()
    replies.get('3')!('hires')
    await third
    expect(qualityOf('3')).toBe('exhigh')
  })

  it('lets a hook choose another level than the one picked for a mod', async () => {
    const levels = [{ id: 'standard', title: '省流', detail: null, like: null }, { id: 'master', title: '母带', detail: null, like: 'hires' }]
    const picked = (quality: string) => connect(source({ qualities: ['standard', 'master'], levels }, { quality }), hooked(['playback.quality']))
    await picked('master')
    const chosen = async (quality: string | null) => {
      answer = method => (method === 'playback.quality' ? quality : null)
      await modAudioPort.chooseQuality(own(), settings)
      return modAudioPort.chosenSettings(own(), settings).modQuality
    }
    expect(await chosen('standard')).toBe('standard')
    expect(asked().at(-1)?.input.quality).toBe('hires')
    // 没有这一档时用最接近的，选的和现在一样就是没有改
    expect([await chosen('lossless'), await chosen('hires'), await chosen(null)]).toEqual(['standard', undefined, undefined])
    await chosen('standard')
    // 用户自己给这个音源换了一档，听用户的
    await picked('standard')
    expect(modAudioPort.chosenSettings(own(), settings).modQuality).toBeUndefined()
  })

  it('forgets addresses when a mod changes', async () => {
    await connect(source())
    const before = modAudioPort.revision()
    expect(modAudioPort.revision()).toBe(before)
    await connect(source({}, { signedInAt: 5 }))
    expect(modAudioPort.revision()).not.toBe(before)
  })

  it('keeps the refusal type for the player', () => {
    expect(new SongRefused('vip', null, null).message).toBe('refused: vip')
  })

  it('reads lyrics with their translation and lets hooks change them', async () => {
    await connect(source(), hooked(['lyrics.load']))
    answer = method => (method === 'source.lyric' ? { lyric: '[00:01.00]雨停了\n[00:05.00]天亮了', translated: '[00:01.00]The rain stopped' } : null)
    const fetched = await fetchModLyrics(own())
    expect(fetched?.lines.map(({ text, translation }) => [text, translation])).toEqual([['雨停了', 'The rain stopped'], ['天亮了', undefined]])
    expect(await changeLyrics(own(), fetched!.lines)).toBeNull()
    answer = (_, { kind, lyric }) => (kind === 'original' ? { lyric: String(lyric).replace('天亮了', '天黑了') } : null)
    const changed = await changeLyrics(own(), fetched!.lines)
    expect(changed?.map(({ text, translation }) => [text, translation])).toEqual([['雨停了', 'The rain stopped'], ['天黑了', undefined]])
    answer = () => '没有'
    router.set('mod_call', () => { throw new Error('down') })
    expect([await fetchModLyrics(own()), await fetchModLyrics(netease('1'))]).toEqual([null, null])
  })
})
