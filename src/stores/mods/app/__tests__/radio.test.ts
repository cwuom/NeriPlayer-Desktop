import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, reactive } from 'vue'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { modTrackId } from '@/modules/mods/songRef'
import type { InstalledMod } from '@/modules/mods/types'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { fakePlaybackDislikes } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string, args: unknown[] = []) => [key, ...args].join(' ') } } }))
const failures: string[] = []
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: (text: string) => failures.push(text) }) }))
const start = () => ({ queue: [] as TrackInfo[], queueEpoch: 0, currentTrack: null as TrackInfo | null, queueIndex: 0, heartbeatEnabled: false })
const dislikes = fakePlaybackDislikes((): TrackInfo[] => player.queue, (): number => player.queueIndex)
const player = reactive({
  ...start(),
  ...dislikes.player,
  playAll: (songs: TrackInfo[]) => {
    Object.assign(player, { queue: songs, queueEpoch: player.queueEpoch + 1, currentTrack: songs[0], queueIndex: 0 })
    return true
  },
  addToQueueEnd: (song: TrackInfo) => {
    player.queue = [...player.queue, song]
  },
  setHeartbeatEnabled: vi.fn(() => { player.heartbeatEnabled = false }),
})
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))

const { useModsStore } = await import('../../index')
const { canStartRadio, radioOperations, useModRadioStore } = await import('../radio')
const { radioMenuItems, runRadioMenuItem } = await import('../radioMenu')

const MOD = 'com.example.test'
const own = (id: string) => normalizeTrack({ id: modTrackId(MOD, id)!, title: `歌${id}`, artist: '谁', album: '', durationMs: 60_000, source: 'mod' })
const song = (id: string) => ({ id, title: `歌${id}`, artist: '谁', durationMs: 60_000 })
const modWith = (methods: string[], over: Partial<InstalledMod> = {}, login: unknown = null) => modOf({
  id: MOD, allowed: ['source', 'player.control', 'library.read'], contributions: { source: { name: '平台', methods, login, levels: [], qualities: [] } as never }, over,
})
const run = (name: string, input: Record<string, unknown> = {}) => Promise.resolve()
  .then(() => radioOperations[name](input, { modId: MOD, modName: 'Test', signal: new AbortController().signal }))
const asked = () => invoke.mock.calls.filter(([command]) => command === 'mod_call')
  .map(([, { method, input }]) => [method, JSON.parse(input as string)] as [string, { song?: { title: string } | null, recent?: { title: string }[] }])

let batches: unknown[] = []
describe('the radio of a mod', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    Object.assign(player, start())
    failures.length = 0
    batches = []
    invoke.mockReset().mockImplementation(async (command: string) => (command === 'mod_call' ? JSON.stringify(batches.shift() ?? null) : command === 'get_home_local_playlists' ? [] : null))
    useModsStore().mods = [modWith(['radio', 'similar'])]
  })

  // 还在放的电台会继续用这一次的商店，不停下会带到下一个测试里
  afterEach(() => {
    useModRadioStore().stop(MOD)
    useModRadioStore().$dispose()
  })

  it('can start only where the source picks songs and the user is signed in', () => {
    const seed = own('1')
    expect(canStartRadio(modWith(['radio']), null)).toBe(true)
    expect(canStartRadio(modWith(['similar']), null)).toBe(false)
    expect(canStartRadio(modWith(['similar']), seed)).toBe(true)
    expect(canStartRadio(modWith(['search']), seed)).toBe(false)
    expect(canStartRadio(modWith(['radio'], {}, { kind: 'web' }), null)).toBe(false)
    expect(canStartRadio(modWith(['radio'], { accountName: '我', accountExpired: true }, { kind: 'web' }), null)).toBe(false)
  })

  it('plays what the source picks, drops doubles and asks again near the end', async () => {
    batches = [[song('1'), song('1'), song('2')], { items: [song('3')] }]
    await run('player.startRadio')
    await vi.waitFor(() => expect(player.queue.map(({ title }) => title)).toEqual(['歌1', '歌2', '歌3']))
    expect(await run('player.radio')).toBe('playing')
    expect(asked()[1][0]).toBe('source.radio')
    expect(asked()[0][1]).toEqual({ song: null, recent: [] })
    expect(asked()[1][1].recent!.map(({ title }) => title)).toEqual(['歌1', '歌2'])
    await run('player.stopRadio')
    expect(await run('player.radio')).toBe('off')
  })

  it('goes on from the last song when the source only knows similar ones', async () => {
    useModsStore().mods = [modWith(['similar'])]
    await expect(run('player.startRadio')).rejects.toThrow('offer radio()')
    batches = [[song('5')], [song('6')]]
    await run('player.startRadio', { song: { source: MOD, ...song('4') } })
    await vi.waitFor(() => expect(asked().length).toBeGreaterThan(1))
    expect(asked().slice(0, 2).map(([method, { song: from }]) => [method, from!.title])).toEqual([['source.similar', '歌4'], ['source.similar', '歌5']])
  })

  it('stops when the mod loses the right to control the player', async () => {
    batches = [[song('1'), song('2'), song('3')]]
    await run('player.startRadio')
    await vi.waitFor(() => expect(useModRadioStore().phaseOf(MOD)).toBe('playing'))
    const mods = useModsStore()
    mods.mods = [{ ...mods.mods[0], allowed: ['source'] }]
    await nextTick()
    expect(useModRadioStore().phaseOf(MOD)).toBe('off')
  })

  it('tells the user when nothing came', async () => {
    batches = [[]]
    await run('player.startRadio')
    await vi.waitFor(() => expect(failures).toEqual(['mods.radio_empty 平台']))
    invoke.mockImplementation(async (command: string) => { if (command === 'mod_call') throw new Error('offline') })
    await run('player.startRadio')
    await vi.waitFor(() => expect(failures).toHaveLength(2))
    expect(failures[1]).toBe('mods.menu_failed 平台')
    expect(invoke.mock.calls.filter(([command]) => command === 'mod_report').at(-1)![1]).toMatchObject({ level: 'e', message: 'radio failed: offline' })
  })

  it('has an item in the menu of its songs, which turns into stop', async () => {
    const other = normalizeTrack({ id: 'netease:1', title: 'x', artist: '', album: '', durationMs: 1, source: 'netease' })
    expect(radioMenuItems(other)).toEqual([])
    expect(radioMenuItems(own('1'))).toMatchObject([{ label: 'mods.play_similar' }])
    expect(runRadioMenuItem('something else', own('1'))).toBe(false)
    expect(runRadioMenuItem('mod-radio', other)).toBe(true)
    batches = [[song('2'), song('3'), song('4')]]
    runRadioMenuItem('mod-radio', own('1'))
    await vi.waitFor(() => expect(useModRadioStore().phaseOf(MOD)).toBe('playing'))
    expect(radioMenuItems(own('1'))).toMatchObject([{ label: 'roaming.stop' }])
    runRadioMenuItem('mod-radio', own('1'))
    expect(useModRadioStore().phaseOf(MOD)).toBe('off')
  })
})
