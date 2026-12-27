import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive, ref } from 'vue'
import { persistTrackSyncPayload, withUpdatedCustomInfoPayload } from '@/modules/lyrics/syncTrackPayload'
import { relabeled } from '@/modules/mods/app/labels'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import type { NowPlayingSheetContext } from '../types'
import { useLyricsEditing } from '../useLyricsEditing'
import { useTrackInfoEditing } from '../useTrackInfoEditing'

const mocks = vi.hoisted(() => ({
  player: null as unknown as Record<string, unknown> & { currentTrack: { id: string; title: string } | null },
  toasts: [] as string[],
  replaced: [] as unknown[],
}))

vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ preferWordTimedLyrics: true }) }))
vi.mock('@/stores/lyricOffset', () => ({ useLyricOffsetStore: () => ({}) }))
vi.mock('@/stores/currentLyrics', () => ({
  useCurrentLyricsStore: () => ({ replace: (lines: unknown) => { mocks.replaced.push(lines) } }),
}))
vi.mock('@/stores/toast', () => ({
  useToastStore: () => ({
    success: (text: string) => { mocks.toasts.push(`success:${text}`) },
    error: (text: string) => { mocks.toasts.push(`error:${text}`) },
  }),
}))
vi.mock('@/modules/lyrics/lyricsFetch', () => ({
  fetchLyrics: vi.fn(), fetchQqSongLyrics: vi.fn(), fetchNeteaseRomanization: async () => '',
}))
vi.mock('@/modules/lyrics/lyricSource', () => ({ rememberLyricSource: vi.fn() }))
vi.mock('@/modules/lyrics/syncTrackPayload', () => ({
  persistTrackSyncPayload: vi.fn(), withUpdatedCustomInfoPayload: vi.fn(() => ({})),
}))
vi.mock('@/modules/persistence/pageWork', () => ({ runPageWork: (work: () => unknown) => work() }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

const REFUSED = ['error:player.edit_track_changed']
const parseLrc = vi.fn(async (_content: string): Promise<unknown[]> => [])
const commitLyricsToTrack = vi.fn()
const goBackToMain = vi.fn()

function context(): NowPlayingSheetContext {
  return {
    ipc: { parseLrc, search: vi.fn(async () => []) },
    moreSheetView: ref('main'),
    goToSubView: vi.fn(), goBackTo: vi.fn(), goBackToMain,
    editableLyricsOfCurrentTrack: () => ({ original: '[00:01.00]a', translation: '', romanization: 'a' }),
    cacheLyricsForTrack: vi.fn(), removeCachedLyricsForCurrentTrack: vi.fn(), commitLyricsToTrack,
  } as unknown as NowPlayingSheetContext
}

function switchTo(id: string) {
  mocks.player.currentTrack = { id, title: id }
}

beforeEach(() => {
  vi.clearAllMocks()
  mocks.toasts = []
  mocks.replaced = []
  mocks.player = reactive({
    currentTrack: { id: 'a', title: 'a' },
    updateCurrentTrackInfo: vi.fn(),
    patchCurrentTrackSyncPayload: vi.fn(),
    restoreOriginalTrackInfo: vi.fn(),
  })
})

describe('song info editor', () => {
  it('saves while the edited song is still playing', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openEditInfo()
    editor.editTitle.value = 'new title'
    await editor.saveEditInfo()
    expect(mocks.player.updateCurrentTrackInfo).toHaveBeenCalledWith(expect.objectContaining({ title: 'new title' }))
    expect(goBackToMain).toHaveBeenCalledOnce()
  })

  it('remembers the own name of a song as the original, not the one a mod shows', async () => {
    const own = { id: 'labels', title: 'own', artist: '', coverUrl: '' } as TrackInfo
    mocks.player.currentTrack = relabeled(own, { title: 'by a mod' })
    const editor = useTrackInfoEditing(context())
    editor.openEditInfo()
    editor.editArtist.value = 'someone'
    await editor.saveEditInfo()
    const original = { title: 'own', artist: '', coverUrl: '' }
    expect(withUpdatedCustomInfoPayload).toHaveBeenLastCalledWith(undefined, expect.objectContaining({ artist: 'someone' }), original)
    editor.openInfoSearch()
    editor.applySearchResult({ id: 'netease:1', title: 'found', artist: 'artist' })
    await editor.confirmApplySearchResult()
    expect(withUpdatedCustomInfoPayload).toHaveBeenLastCalledWith(undefined, expect.objectContaining({ title: 'found' }), original)
  })

  it('writes nothing onto the song that started playing meanwhile, and keeps the form', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openEditInfo()
    editor.editTitle.value = 'new title'
    switchTo('b')
    await editor.saveEditInfo()
    await editor.restoreInfo()
    expect(persistTrackSyncPayload).not.toHaveBeenCalled()
    expect(mocks.player.updateCurrentTrackInfo).not.toHaveBeenCalled()
    expect(mocks.player.restoreOriginalTrackInfo).not.toHaveBeenCalled()
    expect(goBackToMain).not.toHaveBeenCalled()
    expect(editor.editTitle.value).toBe('new title')
    expect(mocks.toasts).toEqual([...REFUSED, ...REFUSED])

    // 重新打开就是编辑正在播放的这一首
    editor.openEditInfo()
    await editor.saveEditInfo()
    expect(mocks.player.updateCurrentTrackInfo).toHaveBeenCalledWith(expect.objectContaining({ title: 'b' }))
  })

  it('writes the restored info back to the playlists', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openEditInfo()
    await editor.restoreInfo()
    expect(mocks.player.restoreOriginalTrackInfo).toHaveBeenCalledOnce()
    expect(persistTrackSyncPayload).toHaveBeenCalledWith(mocks.player.currentTrack)
    expect(goBackToMain).toHaveBeenCalledOnce()
  })

  it('does not apply a search result found for the previous song', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openInfoSearch()
    editor.applySearchResult({ id: 'netease:1', title: 'found', artist: 'artist' })
    switchTo('b')
    await editor.confirmApplySearchResult()
    expect(mocks.player.updateCurrentTrackInfo).not.toHaveBeenCalled()
    expect(mocks.toasts).toEqual(REFUSED)
  })
})

describe('lyrics editor', () => {
  it('neither applies nor clears after the song changed, and keeps the typed lyrics', async () => {
    const editor = useLyricsEditing(context())
    editor.openLyricsEditor()
    editor.lyricsEditorText.value = '[00:01.00]typed'
    switchTo('b')
    await editor.applyLyricsFromEditor()
    await editor.clearLyricsFromEditor()
    expect(commitLyricsToTrack).not.toHaveBeenCalled()
    expect(mocks.replaced).toEqual([])
    expect(editor.lyricsEditorText.value).toBe('[00:01.00]typed')
    expect(mocks.toasts).toEqual([...REFUSED, ...REFUSED])
  })

  it('drops the result when the song changes while the lyrics are being parsed', async () => {
    const parsing = deferred<unknown[]>()
    parseLrc.mockReturnValueOnce(parsing.promise)
    const editor = useLyricsEditing(context())
    editor.openLyricsEditor()
    const applying = editor.applyLyricsFromEditor()
    switchTo('b')
    parsing.resolve([])
    await applying
    expect(commitLyricsToTrack).not.toHaveBeenCalled()
    expect(mocks.toasts).toEqual(REFUSED)
  })

  it('still clears the lyrics of the song being edited', async () => {
    const editor = useLyricsEditing(context())
    editor.openLyricsEditor()
    await editor.clearLyricsFromEditor()
    await flushPromises()
    expect(commitLyricsToTrack).toHaveBeenCalledWith(null, null, 'LOCAL_EDIT', null)
    expect(mocks.toasts).toEqual(['success:player.lyrics_cleared'])
  })
})
