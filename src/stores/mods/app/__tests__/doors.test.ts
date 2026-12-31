import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, reactive, shallowRef, type EffectScope } from 'vue'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { setHookSubscribers } from '@/modules/mods/hooks'
import { modTrackId } from '@/modules/mods/songRef'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string, args: unknown[] = []) => [key, ...args].join(' ') } } }))
const player = reactive({
  currentTrack: null as TrackInfo | null, queue: [] as TrackInfo[], queueIndex: 0, queueEpoch: 0, isPlaying: true, isLoadingAudio: false,
  nextQueueTrack: (): TrackInfo | null => player.queue[player.queueIndex + 1] ?? null,
  relabelTracks: (change: (track: TrackInfo) => TrackInfo) => {
    player.queue = player.queue.map(change)
    player.currentTrack = player.currentTrack && change(player.currentTrack)
  },
})
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
const files = { here: new Set<string>(), broken: new Set<string>() }
const downloads = {
  downloads: [] as object[], ensureDownloadsLoaded: async () => {}, isDownloaded: (id: string) => files.here.has(id), isDownloading: () => false,
  downloadTrack: vi.fn(async ({ id }: TrackInfo) => { files.here.add(id) }),
  deleteDownload: vi.fn(async (id: string) => { if (files.broken.has(id)) throw new Error('/secret/path'); files.here.delete(id) }),
}
vi.mock('@/stores/download', () => ({ useDownloadStore: () => downloads }))

const { useModsStore } = await import('../../index')
const { shareSong } = await import('../../songs')
const { trackShareText } = await import('../../share')
const { answerModQuestion, askedQuestion } = await import('../questions')
const { downloadTags } = await import('../gates')
const { downloadOperations } = await import('../downloads')
const { correctSongs } = await import('../corrections')
const { useArrangedHome } = await import('../homeOrder')
const { collectionSubject, modMenuIcon, modMenuItems, runModMenuItem, songsSubject } = await import('../menu')
const { modsArrangePlaylists, useShownPlaylist } = await import('../lists')

const MOD = 'com.example.test'
const song = (id: string, source = 'netease') =>
  normalizeTrack({ id: `${source}:${id}`, title: `歌${id}`, artist: '谁', album: '', durationMs: 60_000, coverUrl: 'https://p.example/a.jpg', source })
const answers = new Map<string, (input: never) => unknown>()
const asked = (hook: string) => invoke.mock.calls.filter(([command, args]) => command === 'mod_call' && (args as { method: string }).method === hook)
  .map(([, args]) => JSON.parse((args as { input: string }).input) as Record<string, unknown>)
function install(...hooks: string[]) {
  useModsStore().mods = [modOf({
    id: MOD, allowed: ['source', 'network', 'metadata.modify', 'lists.modify', 'downloads', 'ui.share'], hosts: ['img.example'],
    contributions: { hooks, source: { name: '平台', methods: ['link'], login: null } } as never,
  })]
}
const run = (name: string, input: Record<string, unknown> = {}) => Promise.resolve()
  .then(() => downloadOperations[name](input, { modId: MOD, modName: 'Test', signal: new AbortController().signal }))

let scope: EffectScope
describe('what mods change on the way', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    setHookSubscribers(() => useModsStore().running)
    scope = effectScope(true)
    answers.clear()
    files.here = new Set()
    files.broken = new Set()
    Object.values(downloads).forEach(value => 'mockClear' in value && (value as { mockClear: () => void }).mockClear())
    invoke.mockReset().mockImplementation(async (command: string, args: { method: string, input: string }) => {
      if (command === 'get_home_local_playlists') return []
      return command === 'mod_call' ? JSON.stringify(await answers.get(args.method)?.(JSON.parse(args.input) as never) ?? null) : null
    })
  })
  afterEach(() => {
    scope.stop()
    vi.useRealTimers()
  })

  describe('sharing', () => {
    it('writes the name and the page of a song, and lets a mod change it', async () => {
      expect(await trackShareText(song('1'))).toBe('歌1 - 谁\nhttps://music.163.com/song?id=1')
      expect(await trackShareText(song('x', 'local'))).toBe('歌x - 谁')
      install('share.text')
      answers.set('share.text', ({ text, url }: never) => ({ text: `听听这个 ${text as string} (${url as string})` }))
      expect(await trackShareText(song('1'))).toBe('听听这个 歌1 - 谁\nhttps://music.163.com/song?id=1 (https://music.163.com/song?id=1)')
    })

    it('asks the source of a mod for the page of its own song', async () => {
      install()
      const own = { ...song('1'), id: modTrackId(MOD, '1')!, source: 'mod' }
      expect(await trackShareText(own)).toBe('歌1 - 谁')
      answers.set('source.link', () => 'https://m.example/1')
      expect(await trackShareText(own)).toBe('歌1 - 谁\nhttps://m.example/1')
    })
  })

  describe('lists', () => {
    const recommended = (id: string, ...ids: string[]) => ({ id, source: 'netease' as const, section: id, songs: ids.map(one => song(one)), cards: [] })
    const cards = { id: 'lists', source: 'youtube' as const, section: '给你的', songs: [], cards: [{ key: 'youtube:VLa', name: '甲', meta: '' }, { key: 'youtube:VLb', name: '乙', meta: '' }] }
    const own = { id: 'recent', source: '' as const, section: '', songs: [song('9')], cards: [] }

    it('shows the home page as it is until a mod answered, and asks once for each group', async () => {
      const groups = shallowRef([recommended('new', '1', '2'), cards, own])
      const shown = scope.run(() => useArrangedHome(() => groups.value))!
      expect(shown.value(groups.value[0])).toBe(groups.value[0])
      install('recommend.results')
      answers.set('recommend.results', ({ items }: never) => [...items as unknown[]].reverse().slice(0, 1))
      await vi.waitFor(() => expect(shown.value(groups.value[1]).cards.map(({ name }) => name)).toEqual(['乙']))
      expect(shown.value(groups.value[0]).songs.map(({ title }) => title)).toEqual(['歌2'])
      expect(shown.value(own)).toBe(own)
      expect(asked('recommend.results').map(({ source, section, type }) => [source, section, type])).toEqual([['netease', 'new', 'songs'], ['youtube', '给你的', 'playlists']])
      // 首页的状态变得很勤，内容一样就不再问
      groups.value = [recommended('new', '1', '2'), cards, recommended('hot', '3')]
      await vi.waitFor(() => expect(asked('recommend.results')).toHaveLength(3))
      expect(shown.value(groups.value[0]).songs).toHaveLength(1)
      useModsStore().mods = []
      await nextTick()
      expect(shown.value(groups.value[0])).toBe(groups.value[0])
    })

    it('arranges an opened playlist and goes back when the mod is gone', async () => {
      const songs = [song('1'), song('2')]
      const shown = scope.run(() => useShownPlaylist(() => ({ source: 'server', id: 'home/1', title: '列表' }), () => songs))!
      expect([shown.value, modsArrangePlaylists()]).toEqual([songs, false])
      answers.set('playlist.load', ({ items }: never) => [...items as unknown[]].reverse())
      install('playlist.load')
      await vi.waitFor(() => expect(shown.value.map(({ title }) => title)).toEqual(['歌2', '歌1']))
      expect(modsArrangePlaylists()).toBe(true)
      // 服务器的编号里带着是哪一台，不能交出去
      expect(asked('playlist.load')[0]).toMatchObject({ source: 'server', id: expect.not.stringContaining('home') as string })
      useModsStore().mods = []
      expect(shown.value).toBe(songs)
    })
  })

  describe('menus', () => {
    const item = (over: object = {}) => ({ id: 'send', title: '发给朋友', icon: null, targets: ['song', 'songs', 'playlist'], sources: [], ...over })
    const withMenu = (...menu: object[]) => {
      useModsStore().mods = [modOf({ id: MOD, allowed: ['ui.menu'], contributions: { menu } as never })]
    }
    const taps = () => invoke.mock.calls.filter(([command]) => command === 'mod_tapped').map(([, args]) => args as { method: string, input: string })

    it('adds the items of mods under the ones of the app', async () => {
      const subject = songsSubject([song('1'), song('x', 'local')])
      expect(modMenuItems(subject)).toEqual([])
      withMenu(item(), item({ id: 'local', title: '只管本地', sources: ['local'] }), item({ id: 'qq', sources: ['qq'] }))
      expect(modMenuItems(subject).map(entry => ('label' in entry ? entry.label : '—'))).toEqual(['—', '发给朋友', '只管本地'])
      expect(modMenuItems(null)).toEqual([])
      expect(modMenuIcon(`mod/${MOD}/send`, subject)).toBeNull()
    })

    it('hands over what the menu was opened on, only when pressed', async () => {
      withMenu(item())
      expect(runModMenuItem('copy', songsSubject([song('1')]))).toBe(false)
      expect(runModMenuItem(`mod/${MOD}/gone`, songsSubject([song('1')]))).toBe(true)
      expect(taps()).toEqual([])
      const list = collectionSubject({ platform: 'netease', kind: 'playlist', id: '1', title: '列表', coverUrl: 'https://p.example/a.jpg', creator: ' ', songCount: 2 })
      runModMenuItem(`mod/${MOD}/send`, list)
      expect(taps()).toHaveLength(1)
      expect(taps()[0].method).toBe('menu.send')
      expect(JSON.parse(taps()[0].input)).toMatchObject({ playlist: { platform: 'netease', id: '1', title: '列表', songCount: 2 } })
      // 服务器的封面地址里带着登录信息
      expect(collectionSubject({ platform: 'server', kind: 'album', id: 'a', title: '辑', coverUrl: 'https://home.example/cover?t=secret' })!.value())
        .toEqual({ platform: 'server', kind: 'album', id: 'a', title: '辑' })
      expect(collectionSubject(null, null)).toBeNull()
    })
  })

  describe('names and covers', () => {
    it('corrects what is shown and puts it back when the mod is gone', async () => {
      vi.useFakeTimers()
      scope.run(correctSongs)
      install('metadata.load', 'cover.load')
      answers.set('metadata.load', ({ song: { title } }: never) => ({ title: `${title as string}（改）`, coverUrl: 'https://evil.example/a.jpg' }))
      answers.set('cover.load', ({ song: { title } }: never) => (title === '歌1（改）' ? 'https://img.example/b.jpg' : null))
      Object.assign(player, { queue: [song('1'), song('2')], currentTrack: song('1') })
      await nextTick()
      await vi.advanceTimersByTimeAsync(5_000)
      // 封面记着是哪个模组给的，取图时照它的权限来
      const cover = 'https://img.example/b.jpg#neri-mod=com.example.test'
      expect(player.currentTrack).toMatchObject({ title: '歌1（改）', coverUrl: cover })
      // 没有写进权限的网站不能用，封面还是原来的
      expect(player.queue.map(({ title, coverUrl }) => [title, coverUrl])).toEqual([
        ['歌1（改）', cover], ['歌2（改）', 'https://p.example/a.jpg'],
      ])
      useModsStore().mods = []
      await nextTick()
      expect(player.queue.map(({ title }) => title)).toEqual(['歌1', '歌2'])
      expect(player.currentTrack).toMatchObject({ title: '歌1', coverUrl: 'https://p.example/a.jpg' })
    })
  })

  describe('downloads', () => {
    it('writes the names a mod gave into the file', async () => {
      const track = song('1')
      expect(await downloadTags(track)).toBe(track)
      install('download.tags')
      answers.set('download.tags', () => ({ title: '新名字', artist: '新歌手' }))
      expect(await downloadTags(track)).toMatchObject({ id: 'netease:1', title: '新名字', artist: '新歌手' })
      answers.set('download.tags', () => ({ title: ' ' }))
      expect(await downloadTags(track)).toMatchObject({ title: '歌1', artist: '谁' })
    })

    const given = (...ids: string[]) => ids.map(id => shareSong(song(id)))
    const answer = async (yes: boolean) => {
      await vi.waitFor(() => expect(askedQuestion.value).not.toBeNull())
      answerModQuestion(yes)
    }

    it('lists them without saying where they are', async () => {
      install()
      downloads.downloads = [{ id: 'netease:1', title: '歌1', artist: '谁', album: '', durationMs: 1, coverUrl: '', source: 'netease', fileSize: 10, filePath: '/secret/歌1.flac', downloadedAt: 5 }]
      const listed = await run('downloads.list', {})
      expect(listed).toMatchObject({ items: [{ song: { title: '歌1' }, sizeBytes: 10, format: 'flac' }], songs: 1, sizeBytes: 10 })
      expect(JSON.stringify(listed)).not.toContain('secret')
    })

    it('starts only what is missing, after a yes', async () => {
      install()
      files.here.add('netease:1')
      expect(await run('downloads.has', { songs: given('1', '2') })).toEqual([true, false])
      const started = run('downloads.start', { songs: given('1', '2', '2', '3') })
      await answer(true)
      expect(await started).toBe(2)
      expect(await run('downloads.start', { songs: given('1') })).toBe(0)
      const refused = run('downloads.start', { songs: given('4') })
      await answer(false)
      await expect(refused).rejects.toMatchObject({ code: 'declined' })
      await expect(run('downloads.start', { songs: [shareSong(song('x', 'local'))] })).rejects.toThrow('歌x is already a file on this computer')
    })

    it('deletes after a yes, and keeps the paths out of the answer', async () => {
      install()
      files.here = new Set(['netease:1', 'netease:2'])
      files.broken.add('netease:2')
      expect(await run('downloads.delete', { songs: given('3') })).toBe(0)
      const both = run('downloads.delete', { songs: given('1', '2') })
      await answer(true)
      expect(await both).toBe(1)
      const none = run('downloads.delete', { songs: given('2') })
      await answer(true)
      await expect(none).rejects.toThrow('the files could not be deleted')
    })
  })
})
