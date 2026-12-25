// 浏览音源、改歌单、告诉平台收藏了什么
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { modTrackId } from '@/modules/mods/songRef'
import type { InstalledMod, ModSourceSpec } from '@/modules/mods/types'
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
const { useToastStore } = await import('@/stores/toast')
const catalog = await import('../catalog')
const { newPlaylist, readOpened, readSections } = await import('../listings')
const { canCreatePlaylist, useModPlaylistsStore } = await import('../playlists')
const { tellSaved } = await import('../saves')
const { exploreTabs, findTab, libraryTabs, searchEntry } = await import('../sources')

const ID = 'com.example.a'
const METHODS = [
  'search', 'suggest', 'explore', 'exploreMore', 'playlists', 'savedAlbums', 'savedArtists', 'playlist', 'album', 'artist', 'artistItems',
  'link', 'open', 'create', 'rename', 'delete', 'add', 'remove', 'save',
]
const spec = (over: Partial<ModSourceSpec> = {}): ModSourceSpec => ({
  name: '示例', icon: null, qualities: [], methods: METHODS, levels: [], kinds: [], tags: [], linkHosts: ['a.example'], login: null, ...over,
})
const mod = (over: Partial<ModSourceSpec> = {}, rest: Partial<InstalledMod> = {}): InstalledMod =>
  modOf({ id: ID, allowed: ['source', 'network'], hosts: ['img.example'], contributions: { source: spec(over) }, over: rest })
const song = (id: string, title = `歌${id}`) => ({ id, title, artist: '林间', album: '辑', durationMs: 200_000 })
const track = (id: string, title: string, durationMs = 200_000) =>
  ({ id, title, artist: '林间', album: '辑', durationMs, coverUrl: '', audioUrl: '', source: id.split(':')[0] })

describe('browsing', () => {
  let router: ReturnType<typeof createInvokeRouter>
  let answers: Record<string, (input: Record<string, unknown>) => unknown>
  const asked = (method: string) => router.callsOf('mod_call').filter(({ args }) => args?.method === `source.${method}`)
    .map(({ args }) => JSON.parse(String(args?.input)) as Record<string, unknown>)

  async function connect(...mods: InstalledMod[]) {
    router.set('mod_connect', () => mods)
    await useModsStore().connect('zh-CN')
  }

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    answers = {}
    router.on('mod_call', (args) => {
      const answer = answers[String(args?.method).replace('source.', '')]
      if (!answer) throw new Error(`no answer for ${String(args?.method)}`)
      return JSON.stringify(answer(JSON.parse(String(args?.input)) as Record<string, unknown>) ?? null)
    })
    router.on('mod_report', () => null)
    setActivePinia(createPinia())
  })

  it('reads every kind of list and drops what makes no sense', async () => {
    await connect(mod())
    answers.search = () => ({ items: [song('1'), song('1'), { id: '2' }, song('3')], hasMore: true })
    const found = await catalog.searchSource(ID, '雨', 2, null)
    expect([found.value.songs.map(({ title }) => title), found.hasMore]).toEqual([['歌1', '歌3'], true])
    expect(asked('search')).toEqual([{ query: '雨', page: 2 }])
    answers.search = () => ({ items: [], hasMore: true })
    expect((await catalog.searchSource(ID, '雨', 3, { id: 'albums', title: null, type: null })).hasMore).toBe(false)
    answers.suggest = () => ['一', { text: '二' }, '一', '']
    expect(await catalog.suggestWords(ID, '')).toEqual(['一', '二'])
    answers.savedAlbums = () => ({ items: [{ id: 'a', title: '辑', artist: '林间', coverUrl: 'https://other.example/1.jpg' }, {}], hasMore: true })
    const saved = await catalog.savedTargets(ID, 'album', 1)
    expect([saved.value, saved.hasMore]).toEqual([
      [{ modId: ID, kind: 'album', id: 'a', title: '辑', subtitle: '林间', coverUrl: '', songCount: null }], true,
    ])
  })

  it('fills in what the page knew before', async () => {
    await connect(mod())
    const known = newPlaylist(ID, 'p', '旧名')
    answers.playlist = () => [song('1')]
    expect((await catalog.playlistSongs(known, 1)).value.about).toBe(known)
    answers.playlist = () => ({ items: [song('1')], title: '新名', creator: { name: '小满' }, songCount: 9, coverUrl: 'https://img.example/1.jpg' })
    expect((await catalog.playlistSongs(known, 1)).value.about).toMatchObject({
      title: '新名', creator: '小满', songCount: 9, coverUrl: `https://img.example/1.jpg#neri-mod=${ID}`,
    })
    answers.artist = () => ({ name: '林间', facts: ['一', ''], tabs: ['albums', { id: 'live', title: '现场' }, 'nonsense'], followed: true })
    const page = await catalog.artistPage({ modId: ID, id: 'x', name: '', coverUrl: '', detail: '' })
    expect(page).toMatchObject({ artist: { name: '林间' }, facts: ['一'], followed: true })
    expect(page.tabs.map(({ id, type }) => [id, type])).toEqual([['albums', 'albums'], ['live', 'songs']])
    answers.artist = () => 'text'
    await expect(catalog.artistPage({ modId: ID, id: 'x', name: '', coverUrl: '', detail: '' })).rejects.toThrow()
  })

  it('opens a page from an address that carries nothing', async () => {
    const opened = (kind: string, state: unknown = null) => readOpened(mod(), kind, 'x', state)
    expect(opened('playlist')).toMatchObject({ kind: 'playlist', value: { id: 'x', editable: false } })
    expect(opened('playlist', { id: 'other', title: '名', editable: true })).toMatchObject({ value: { id: 'x', title: '名', editable: true } })
    expect(opened('artist', { name: '林间' })).toMatchObject({ value: { id: 'x', name: '林间' } })
    expect(opened('section', { type: 'albums' })).toMatchObject({ value: { type: 'albums' } })
    expect([opened('toString'), opened('nothing')]).toEqual([null, null])
  })

  it('keeps sections with the same id apart', () => {
    const section = (id: string | undefined, more = true) => ({ id, title: '新歌', type: 'songs', items: [song('1')], more })
    const { value } = readSections(mod(), [section('a'), section('a'), section(undefined), { id: 'empty', items: [] }])
    expect(value.map(({ id, more }) => [id, more])).toEqual([['a', true], ['a#2', false], ['songs:新歌', false]])
  })

  it('refuses to ask a mod that is off or cannot do it', async () => {
    await connect(mod({ methods: ['search'] }), modOf({ id: 'com.example.off', over: { running: false } }))
    await expect(catalog.suggestWords(ID, '')).rejects.toThrow('does not support')
    await expect(catalog.suggestWords('com.example.off', '')).rejects.toThrow('not running')
    expect(router.callsOf('mod_call')).toEqual([])
  })

  it('opens links and only gives out plain addresses', async () => {
    await connect(mod())
    answers.open = () => null
    expect(await catalog.openLink('https://a.example/1')).toBeNull()
    answers.open = () => ({ song: song('1') })
    expect(await catalog.openLink('https://a.example/1')).toMatchObject({ song: { title: '歌1' } })
    answers.open = () => ({ artist: { id: 'x', name: '林间' } })
    expect(await catalog.openLink('https://a.example/1')).toMatchObject({ target: { kind: 'artist', title: '林间' } })
    answers.open = () => { throw new Error('down') }
    await expect(catalog.openLink('https://a.example/1')).rejects.toThrow('down')
    expect([catalog.modLinkIn('听《歌》 https://a.example/1'), catalog.modLinkIn('https://b.example/1'), await catalog.openLink('not a link')])
      .toEqual(['https://a.example/1', null, null])
    const target = { modId: ID, kind: 'album' as const, id: 'x', title: '辑', subtitle: '', coverUrl: '', songCount: null }
    answers.link = () => ({ url: 'https://a.example/x' })
    expect(await catalog.linkOf(target)).toBe('https://a.example/x')
    answers.link = () => 'javascript:alert(1)'
    expect(await catalog.linkOf(target)).toBeNull()
  })

  it('adds only the songs it is sure about', async () => {
    await connect(mod())
    const playlists = useModPlaylistsStore()
    const list = newPlaylist(ID, 'p', '通勤')
    answers.add = () => null
    answers.search = ({ query }) => (String(query).includes('雨停以后') ? [song('9', '雨停以后')] : [song('8', '完全两样')])
    const own = { ...track(modTrackId(ID, '1')!, '歌1'), source: 'mod' }
    expect(await playlists.add(list, [own, track('netease:1', '雨停以后'), track('netease:2', '找不到的歌', 9_000)])).toBe(true)
    expect(asked('add').map(({ songs }) => (songs as { id: string }[]).map(({ id }) => id))).toEqual([['1', '9']])
    expect(playlists.revisions[ID]).toBe(1)
    expect(await playlists.add(list, [track('netease:2', '找不到的歌', 9_000)])).toBe(true)
    expect(asked('add')).toHaveLength(1)
  })

  it('creates, renames, empties and deletes a playlist', async () => {
    await connect(mod())
    const playlists = useModPlaylistsStore()
    answers.create = () => ({ id: 77 })
    answers.add = answers.rename = answers.remove = answers.delete = () => null
    const own = { ...track(modTrackId(ID, '1')!, '歌1'), source: 'mod' }
    expect(await playlists.create(ID, '周末')).toBe(true)
    expect(await playlists.addToNew(ID, '周末', [own])).toBe(true)
    expect(asked('add')[0].id).toBe('77')
    const list = newPlaylist(ID, 'p', '通勤')
    expect(await playlists.rename(list, '上班', '说明')).toBe(true)
    expect(await playlists.remove(list, [own])).toBe(true)
    expect(await playlists.erase(list)).toBe(true)
    expect([asked('rename')[0], asked('delete')[0]]).toEqual([{ id: 'p', title: '上班', description: '说明' }, { id: 'p' }])
    expect(playlists.revisions[ID]).toBe(6)
    answers.create = () => ({})
    expect(await playlists.create(ID, '坏的')).toBe(false)
    expect(useToastStore().messages.at(-1)?.text).toContain('示例')
    expect([playlists.canEdit(list, 'rename'), playlists.canEdit({ ...list, editable: false }, 'rename')]).toEqual([true, false])
  })

  it('offers its own playlists for adding only when signed in', async () => {
    const login = { hint: '', form: true, qr: false, web: null, fields: [] }
    await connect(modOf({ id: ID, allowed: ['source', 'account'], contributions: { source: spec({ login }) } }))
    const playlists = useModPlaylistsStore()
    expect([playlists.targets(), canCreatePlaylist(useModsStore().find(ID)!)]).toEqual([[], false])
    await tellSaved({ modId: ID, kind: 'album', id: 'x', title: '辑', subtitle: '', coverUrl: '', songCount: null }, true)
    expect(asked('save')).toEqual([])
    await connect(mod())
    answers.playlists = () => [{ id: '1', title: '我的', editable: true }, { id: '2', title: '别人的', editable: false }]
    expect(playlists.targets()).toHaveLength(1)
    expect((await playlists.open(ID)).map(({ id }) => id)).toEqual(['1'])
    answers.save = () => null
    await tellSaved({ modId: ID, kind: 'album', id: 'x', title: '辑', subtitle: '', coverUrl: '', songCount: null }, false)
    expect(asked('save')).toEqual([{ target: { type: 'album', id: 'x', title: '辑' }, saved: false }])
    answers.save = () => { throw new Error('down') }
    await tellSaved({ modId: ID, kind: 'album', id: 'x', title: '辑', subtitle: '', coverUrl: '', songCount: null }, true)
    expect(useToastStore().messages.at(-1)?.type).toBe('error')
  })

  it('has no tabs without mods, one per source and one for the scripts', async () => {
    expect([exploreTabs(), libraryTabs()]).toEqual([[], []])
    const script = modOf({
      id: 'lx.one', allowed: ['source'],
      contributions: { lxSources: { tx: { name: 'tx', qualities: ['320k'] }, wy: { name: 'wy', qualities: ['320k'] } } },
    })
    await connect(mod(), modOf({ id: 'com.example.b', allowed: ['source'], contributions: { source: spec({ methods: ['url'] }) } }), script)
    const tabs = exploreTabs()
    expect(tabs.map(({ key, entries }) => [key, entries.map(({ id }) => id)])).toEqual([[`mod:${ID}`, [ID]], ['mod:neri.lx', ['neri.lx/tx', 'neri.lx/wy']]])
    expect(libraryTabs().map(({ key }) => key)).toEqual([`mod:${ID}`])
    expect(findTab(tabs, 'mod:neri.lx/tx')).toMatchObject({ entryId: 'neri.lx/tx' })
    expect([findTab(tabs, `mod:${ID}`)?.entryId, findTab(tabs, 'mod:com.example.none')]).toEqual([null, null])
    router.on('lx_search', () => [{ title: '歌', artist: '', album: '', durationMs: 1, coverUrl: null, id: { songmid: 'm1' } }, { title: '坏', id: {} }], () => [])
    const entry = tabs[1].entries[0]
    const first = await searchEntry(entry, '歌', 1, null)
    expect([first.value.songs.length, first.hasMore]).toEqual([1, true])
    expect(router.callsOf('lx_search')[0].args).toEqual({ platform: 'tx', query: '歌', page: 1 })
    expect((await searchEntry(entry, '歌', 2, null)).hasMore).toBe(false)
  })
})
