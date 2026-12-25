import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { setHookSubscribers } from '@/modules/mods/hooks'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn())
const recorded = vi.hoisted(() => [] as string[])
const shown = vi.hoisted(() => [] as string[])
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string, args: unknown[] = []) => [key, ...args].join(' ') } } }))
vi.mock('@/stores/history', () => ({ useHistoryStore: () => ({
  record: ({ title }: TrackInfo) => recorded.push(title), recordLate: ({ title }: TrackInfo, at: number) => recorded.push(`${title} ${at}`),
}) }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => ({ isInSession: false }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ show: (text: string) => shown.push(text) }) }))

const { useModsStore } = await import('../../index')
const { askBeforePlay, downloadTags, failureAction, mayDownload, recordHistory, reportFailed, setModActionOpener, watchPlayer } = await import('../gates')

const song: TrackInfo = { id: 'netease:1', title: '歌', artist: '谁', album: '', durationMs: 1, coverUrl: '', audioUrl: '' }
const answers = new Map<string, unknown>()
const asked = () => invoke.mock.calls.filter(([command]) => command === 'mod_call').map(([, args]) => (args as { method: string }).method)

function install(...hooks: string[]) {
  useModsStore().mods = [modOf({ allowed: ['playback.modify', 'history.modify', 'downloads'], contributions: { hooks } as never })]
}

describe('questions at the doors of the player', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    setHookSubscribers(() => useModsStore().running)
    answers.clear()
    recorded.length = 0
    shown.length = 0
    invoke.mockReset().mockImplementation(async (command: string, args: { method: string }) =>
      (command === 'mod_call' ? JSON.stringify(answers.get(args.method) ?? null) : null))
  })

  it('cost nothing while no mod wants them', async () => {
    await askBeforePlay(song)
    recordHistory(song)
    expect(recorded).toEqual(['歌'])
    expect(await mayDownload(song)).toBe(true)
    expect(await downloadTags(song)).toBe(song)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('skip a song a mod does not want to play, and name the mod', async () => {
    install('player.beforePlay')
    await expect(askBeforePlay(song)).resolves.toBeUndefined()
    answers.set('player.beforePlay', false)
    await expect(askBeforePlay(song)).rejects.toMatchObject({ reason: 'mod_refused', message: 'mods.refused_play Test 歌' })
    expect(asked()).toHaveLength(2)
  })

  it('leave a song out of the history without a word', async () => {
    install('history.record')
    answers.set('history.record', false)
    recordHistory(song)
    await vi.waitFor(() => expect(asked()).toHaveLength(1))
    await Promise.resolve()
    expect([recorded, shown]).toEqual([[], []])
  })

  it('date a play from its start, not from the answer of the mod', async () => {
    install('history.record')
    const now = vi.spyOn(Date, 'now').mockReturnValue(1_000)
    recordHistory(song)
    now.mockReturnValue(9_000)
    await vi.waitFor(() => expect(recorded).toEqual(['歌 1000']))
    now.mockRestore()
  })

  it('tell the user why a download did not start', async () => {
    install('download.before', 'download.tags')
    answers.set('download.tags', { title: ' 新名 ' })
    expect(await downloadTags(song)).toMatchObject({ id: 'netease:1', title: '新名', artist: '谁' })
    answers.set('download.before', false)
    expect(await mayDownload(song)).toBe(false)
    expect(shown).toEqual(['mods.refused_download Test 歌'])
  })

  it('pass on failures only while somebody listens', () => {
    reportFailed(song, new Error('x'), 'x')
    const failed = vi.fn()
    watchPlayer({ failed, completed: vi.fn(), downloaded: vi.fn() })
    reportFailed(null, null, 'x')
    reportFailed(song, new Error('x'), '放不出来')
    watchPlayer(null)
    expect(failed.mock.calls).toEqual([[song, null, '放不出来', null]])
  })

  it('show the button of a mod once somebody can open it', () => {
    const action = { type: 'page', id: 'one' } as never
    expect(failureAction(action)).toBeUndefined()
    const open = vi.fn()
    setModActionOpener(() => ({ label: '看看', open }))
    failureAction(action)!.action!.handler()
    expect(open).toHaveBeenCalledOnce()
    expect(failureAction(null)).toBeUndefined()
    setModActionOpener(null)
  })
})
