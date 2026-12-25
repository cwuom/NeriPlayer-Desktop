import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { normalizeTrack } from '@/modules/playback/trackModel'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ queue: [] }) }))

const { useModsStore } = await import('../../index')
const { shareSong } = await import('../../songs')
const { historyOperations } = await import('../history')

const run = (name: string, input: Record<string, unknown> = {}) => Promise.resolve()
  .then(() => historyOperations[name](input, { modId: 'com.example.test', modName: 'Test', signal: new AbortController().signal }))
const at = new Date(2026, 11, 1, 12).getTime()
const row = (key: string, playCount: number) => ({
  identityKey: key, name: `歌${key}`, artist: '谁', album: '辑', albumId: '', coverUrl: null, playCount, totalListenMs: playCount * 1_000, firstPlayedAt: at, lastPlayedAt: at,
})
const given = (id: string) => shareSong(normalizeTrack({ id: `netease:${id}`, title: `歌${id}`, artist: '谁', album: '', durationMs: 1, source: 'netease' }))

describe('what mods read about listening', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    useModsStore().mods = [modOf({ allowed: ['history.read'] })]
    invoke.mockReset().mockImplementation(async (command: string, args: { track?: { id: string } }) => {
      if (command === 'query_playback_history') return { stats: [row('1', 3), row('2', 1)], days: [{ ...row('1', 3), dayStartAt: at }], hourListenMs: [] }
      // 第二首已经还原不出能放的歌
      if (command === 'get_playback_stat_tracks') return [{ id: 'netease:1', title: '歌1', artist: '谁', source: 'netease' }, null]
      return command === 'get_track_playback_stat' && args.track!.id === 'netease:1' ? row('1', 3) : null
    })
  })

  it('gives the songs with how often they were played, by name when nothing else is left', async () => {
    const { items } = await run('history.songs') as { items: { song: { title: string }, plays: number }[] }
    expect(items.map(({ song, plays }) => [song.title, plays])).toEqual([['歌1', 3], ['歌2', 1]])
    expect(await run('history.records')).toMatchObject({ items: [{ day: '2026-12-01', song: { title: '歌1' }, plays: 3 }], next: null })
    expect(await run('history.artists')).toMatchObject({ items: [{ name: '谁', songs: 2, plays: 4 }] })
  })

  it('answers for each song in the given order', async () => {
    expect(await run('history.of', { songs: [given('2'), given('1')] })).toMatchObject([null, { plays: 3, listenMs: 3_000 }])
    invoke.mockImplementation(async (command: string) => { if (command === 'get_track_playback_stat') throw new Error('busy') })
    await expect(run('history.of', { songs: [given('1')] })).rejects.toThrow('busy')
    await expect(run('history.of', { songs: [] })).rejects.toThrow('unknown song')
  })
})
