import { ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { useSelectionActions } from '../useSelectionActions'

type Mark = { deviceId: string, counter: number }
interface Toast { text: string, type: string, undo?: () => void | Promise<void> }

const mocks = vi.hoisted(() => ({
  toasts: [] as Toast[],
  next: null as unknown as (tracks: TrackInfo[]) => Promise<{ added: number, refused: number } | null>,
  add: null as unknown as (tracks: TrackInfo[], keepAddedAt?: boolean) => Promise<Mark[]>,
  undone: [] as Mark[][],
  undo: null as unknown as () => Promise<number>,
}))

vi.mock('vue-i18n', () => ({
  useI18n: () => ({ t: (key: string, params?: { count?: number }) => (params ? `${key} ${params.count}` : key) }),
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/modules/persistence/pageWork', () => ({ runPageWork: (work: () => unknown) => work() }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ addTracksToQueueNext: (tracks: TrackInfo[]) => mocks.next(tracks) }) }))
vi.mock('@/stores/likedSongs', () => ({
  useLikedSongsStore: () => ({
    addFavorites: (tracks: TrackInfo[], keepAddedAt?: boolean) => mocks.add(tracks, keepAddedAt),
    undoAddFavorites: (marks: Mark[]) => { mocks.undone.push(marks); return mocks.undo() },
  }),
}))
vi.mock('@/stores/toast', () => ({
  useToastStore: () => ({
    show: (text: string, type = 'info', options?: { action?: { handler: () => void } }) => {
      mocks.toasts.push({ text, type, undo: options?.action?.handler })
    },
    success: (text: string) => { mocks.toasts.push({ text, type: 'success' }) },
    error: (text: string) => { mocks.toasts.push({ text, type: 'error' }) },
  }),
}))

const track = (id: string, disabled?: string) => ({ id, title: id, modInfo: disabled ? { disabled } : undefined }) as TrackInfo

function setup(...tracks: TrackInfo[]) {
  const selected = ref(tracks)
  const leave = vi.fn(() => { selected.value = [] })
  return { selected, leave, ...useSelectionActions(selected, leave) }
}
const said = () => mocks.toasts.map(toast => `${toast.type}:${toast.text}`)

describe('actions on selected songs', () => {
  beforeEach(() => {
    mocks.toasts = []
    mocks.undone = []
    mocks.next = tracks => Promise.resolve({ added: tracks.length, refused: 0 })
    mocks.add = tracks => Promise.resolve(tracks.map((_, counter) => ({ deviceId: 'd', counter })))
    mocks.undo = () => Promise.resolve(1)
  })

  it('plays the playable ones next and leaves the selection', async () => {
    const sent: string[][] = []
    mocks.next = tracks => { sent.push(tracks.map(item => item.id)); return Promise.resolve({ added: 2, refused: 1 }) }
    const page = setup(track('a'), track('b', 'no licence'), track('c'))
    await page.playSelectedNext()
    expect(sent).toEqual([['a', 'c']])
    expect(said()).toEqual(['success:player.selection_next_done 2', 'error:player.selection_refused 1'])
    expect(page.leave).toHaveBeenCalledOnce()
  })

  it('stays when another part of the same video was chosen while waiting', async () => {
    const part = (cid: number) => ({ ...track('bilibili:7'), source: 'bilibili', album: `Bilibili|${cid}|BV1` }) as TrackInfo
    const page = setup(part(1))
    mocks.next = () => { page.selected.value = [part(2)]; return Promise.resolve({ added: 1, refused: 0 }) }
    await page.playSelectedNext()
    expect(page.leave).not.toHaveBeenCalled()
  })

  it('favorites an imported playlist with its own added times', async () => {
    const sent: [number | undefined, boolean | undefined][] = []
    mocks.add = (tracks, keepAddedAt) => { sent.push([tracks[0].addedAt, keepAddedAt]); return Promise.resolve([]) }
    const selected = ref([track('netease:1')])
    await useSelectionActions(selected, vi.fn(), () => [{ ...selected.value[0], addedAt: 900 }]).favoriteSelected()
    await useSelectionActions(selected, vi.fn(), () => null).favoriteSelected()
    expect(sent).toEqual([[900, true], [undefined, false]])
  })

  it('keeps the selection when nothing was queued', async () => {
    const page = setup(track('a', 'no licence'))
    await page.playSelectedNext()
    expect(said()).toEqual(['info:no licence'])

    page.selected.value = [track('a')]
    mocks.next = () => Promise.resolve(null)
    await page.playSelectedNext()
    mocks.next = () => Promise.resolve({ added: 0, refused: 1 })
    await page.playSelectedNext()
    expect(said().slice(1)).toEqual(['error:player.selection_refused 1'])
    expect(page.leave).not.toHaveBeenCalled()
  })

  it('takes back exactly what one tap added', async () => {
    const page = setup(track('a'), track('b'))
    await page.favoriteSelected()
    expect(said()).toEqual(['success:player.selection_favorite_done 2'])
    expect(page.leave).toHaveBeenCalledOnce()

    await mocks.toasts[0].undo!()
    expect(mocks.undone).toEqual([[{ deviceId: 'd', counter: 0 }, { deviceId: 'd', counter: 1 }]])
    expect(said().at(-1)).toBe('info:player.selection_favorite_undone')

    mocks.undo = () => Promise.resolve(0)
    await mocks.toasts[0].undo!()
    expect(mocks.toasts).toHaveLength(2)
    mocks.undo = () => Promise.reject(new Error('disk'))
    await mocks.toasts[0].undo!()
    expect(said().at(-1)).toBe('error:common.action_failed')
  })

  it('offers no undo when all of them were favorites already', async () => {
    mocks.add = () => Promise.resolve([])
    const page = setup(track('a'))
    await page.favoriteSelected()
    expect(said()).toEqual(['info:player.selection_favorite_already'])
    expect(mocks.toasts[0].undo).toBeUndefined()
    expect(page.leave).toHaveBeenCalledOnce()
  })

  it('keeps the selection when saving failed, and can be tapped again', async () => {
    mocks.add = () => Promise.reject(new Error('disk'))
    const page = setup(track('a'))
    await page.favoriteSelected()
    expect(said()).toEqual(['error:common.action_failed'])
    expect(page.leave).not.toHaveBeenCalled()
    mocks.add = () => Promise.resolve([{ deviceId: 'd', counter: 1 }])
    await page.favoriteSelected()
    expect(page.leave).toHaveBeenCalledOnce()
  })

  it('writes once for a double tap and does not close a selection that changed meanwhile', async () => {
    let finish = (_marks: Mark[]) => {}
    const add = vi.fn(() => new Promise<Mark[]>(resolve => { finish = resolve }))
    mocks.add = add
    const page = setup(track('a'))
    const [first, second] = [page.favoriteSelected(), page.favoriteSelected()]
    page.selected.value = [track('a'), track('b')]
    finish([{ deviceId: 'd', counter: 1 }])
    await Promise.all([first, second])
    expect(add).toHaveBeenCalledOnce()
    expect(page.leave).not.toHaveBeenCalled()
  })
})
