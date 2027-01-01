import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive, ref } from 'vue'
import { persistTrackSyncPayload } from '@/modules/lyrics/syncTrackPayload'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import { createTrackEditing } from '@/stores/player/trackEditing'
import type { TrackInfo } from '@/types/track'
import type { NowPlayingSheetContext } from '../types'
import { useLyricsEditing } from '../useLyricsEditing'
import { useTrackInfoEditing } from '../useTrackInfoEditing'

const romanization = vi.hoisted(() => vi.fn(async () => ''))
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
  fetchLyrics: vi.fn(), fetchQqSongLyrics: vi.fn(), fetchNeteaseRomanization: romanization,
}))
vi.mock('@/modules/lyrics/lyricSource', () => ({ rememberLyricSource: vi.fn() }))
vi.mock('@/modules/lyrics/syncTrackPayload', () => ({
  persistTrackSyncPayload: vi.fn(),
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
    saveCustomTrackInfo: vi.fn(),
    restoreOriginalTrackInfo: vi.fn(() => ['title']),
  })
})

describe('song info editor', () => {
  it('saves while the edited song is still playing', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openEditInfo()
    editor.editTitle.value = 'new title'
    await editor.saveEditInfo()
    expect(mocks.player.saveCustomTrackInfo).toHaveBeenCalledWith({ title: 'new title' })
    expect(persistTrackSyncPayload).toHaveBeenCalledWith({ ...mocks.player.currentTrack, syncPayload: { customName: null } })
    expect(goBackToMain).toHaveBeenCalledOnce()
  })

  it('saves only the fields the user changed, as the rest may be what a mod shows', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openEditInfo()
    editor.editArtist.value = 'someone'
    await editor.saveEditInfo()
    expect(mocks.player.saveCustomTrackInfo).toHaveBeenLastCalledWith({ artist: 'someone' })
    editor.openEditInfo()
    editor.editTitle.value = ''
    editor.editCoverUrl.value = 'cover'
    await editor.saveEditInfo()
    expect(mocks.player.saveCustomTrackInfo).toHaveBeenLastCalledWith({ title: '', coverUrl: 'cover' })
    vi.mocked(persistTrackSyncPayload).mockClear()
    editor.openEditInfo()
    await editor.saveEditInfo()
    expect(mocks.player.saveCustomTrackInfo).toHaveBeenCalledTimes(2)
    expect(persistTrackSyncPayload).not.toHaveBeenCalled()
  })

  it('saves the chosen fields of a search result with the song it matched', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openInfoSearch()
    editor.applySearchResult({ id: 'netease:1', title: 'found', artist: 'artist' })
    editor.applyInfoFields.value = { title: true, artist: false, cover: false, lyrics: false }
    await editor.confirmApplySearchResult()
    expect(mocks.player.saveCustomTrackInfo).toHaveBeenCalledWith({ title: 'found', matchedSongId: 'netease:1' })
  })

  it('writes nothing onto the song that started playing meanwhile, and keeps the form', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openEditInfo()
    editor.editTitle.value = 'new title'
    switchTo('b')
    await editor.saveEditInfo()
    await editor.restoreInfo()
    expect(persistTrackSyncPayload).not.toHaveBeenCalled()
    expect(mocks.player.saveCustomTrackInfo).not.toHaveBeenCalled()
    expect(mocks.player.restoreOriginalTrackInfo).not.toHaveBeenCalled()
    expect(goBackToMain).not.toHaveBeenCalled()
    expect(editor.editTitle.value).toBe('new title')
    expect(mocks.toasts).toEqual([...REFUSED, ...REFUSED])

    // 重新打开就是编辑正在播放的这一首
    editor.openEditInfo()
    await editor.saveEditInfo()
    expect(goBackToMain).toHaveBeenCalledOnce()
  })

  it('writes the restored info back to the playlists', async () => {
    // 从旧的播放历史放起来的，歌词和没还原的几项可能没有歌单里的新
    Object.assign(mocks.player.currentTrack!, { syncPayload: { addedAt: 5, matchedLyric: 'old', customName: null, originalName: null, customArtist: 'old', matchedSongId: '1' } })
    const editor = useTrackInfoEditing(context())
    editor.openEditInfo()
    await editor.restoreInfo()
    expect(mocks.player.restoreOriginalTrackInfo).toHaveBeenCalledOnce()
    expect(persistTrackSyncPayload).toHaveBeenCalledWith({ ...mocks.player.currentTrack, syncPayload: { customName: null, originalName: null } })
    expect(goBackToMain).toHaveBeenCalledOnce()
  })

  it('leaves the form at once, and tells when a playlist could not be written', async () => {
    const editor = useTrackInfoEditing(context())
    for (const act of [
      () => { editor.editTitle.value = 'new title'; return editor.saveEditInfo() },
      () => editor.restoreInfo(),
    ]) {
      const writing = deferred<null>()
      vi.mocked(persistTrackSyncPayload).mockReturnValueOnce(writing.promise)
      goBackToMain.mockClear()
      mocks.toasts = []
      editor.openEditInfo()
      const done = act()
      expect(goBackToMain).toHaveBeenCalledOnce()
      writing.resolve(null)
      await done
      expect(goBackToMain).toHaveBeenCalledOnce()
      expect(mocks.toasts).toEqual(['error:player.info_playlist_save_failed'])
    }

    // 关掉播放页再打开，表单里没有新的改动，也要把没写成的补上；写成以后就不再写
    vi.mocked(persistTrackSyncPayload).mockClear()
    const reopened = useTrackInfoEditing(context())
    for (let i = 0; i < 2; i++) {
      reopened.openEditInfo()
      await reopened.saveEditInfo()
    }
    expect(persistTrackSyncPayload).toHaveBeenCalledOnce()
    expect(persistTrackSyncPayload).toHaveBeenCalledWith(expect.objectContaining({ syncPayload: { customName: null, originalName: null } }))
    expect(mocks.toasts.slice(1)).toEqual(['success:player.info_applied', 'success:player.info_applied'])
  })

  it('keeps the unsaved fields of two parts of one video apart', async () => {
    const part = (cid: number) => ({ id: 'bilibili:BV1xx411c7mD', title: `P${cid}`, artist: 'up', source: 'bilibili', album: `Bilibili|${cid}|BV1xx411c7mD` })
    const sent = () => Object.keys(vi.mocked(persistTrackSyncPayload).mock.lastCall![0]!.syncPayload!)
    const editor = useTrackInfoEditing(context())
    mocks.player.currentTrack = part(11)
    vi.mocked(persistTrackSyncPayload).mockResolvedValueOnce(null)
    editor.openEditInfo()
    editor.editTitle.value = 'mine'
    await editor.saveEditInfo()

    mocks.player.currentTrack = part(22)
    editor.openEditInfo()
    editor.editArtist.value = 'me'
    await editor.saveEditInfo()
    expect(sent()).toEqual(['customArtist'])

    mocks.player.currentTrack = part(11)
    editor.openEditInfo()
    await editor.saveEditInfo()
    expect(persistTrackSyncPayload).toHaveBeenCalledTimes(3)
    expect(sent()).toEqual(['customName'])
  })

  describe('with a song played again from a playlist that missed the edit', () => {
    const stored = (): TrackInfo => ({
      id: 'netease:1', playlistKey: 'k', title: 'mine', artist: 'someone', album: '', durationMs: 1, coverUrl: '', audioUrl: '',
      syncPayload: { customName: 'mine', originalName: 'own' },
    })
    const sent = () => vi.mocked(persistTrackSyncPayload).mock.lastCall![0]!

    /** 用真的编辑逻辑，`fail` 里的改动没存进歌单，之后从歌单重新点播 */
    async function replayedAfter(fail: (editor: ReturnType<typeof useTrackInfoEditing>) => Promise<void>) {
      const currentTrack = ref<TrackInfo | null>(stored())
      mocks.player = reactive({ currentTrack, ...createTrackEditing(currentTrack, ref([]), ref(-1)) }) as unknown as typeof mocks.player
      const editor = useTrackInfoEditing(context())
      editor.openEditInfo()
      vi.mocked(persistTrackSyncPayload).mockResolvedValueOnce(null)
      await fail(editor)
      currentTrack.value = stored()
      editor.openEditInfo()
      return editor
    }

    it('saves the values that were lost, not the old ones', async () => {
      const editor = await replayedAfter((form) => { form.editTitle.value = 'newer'; return form.saveEditInfo() })
      expect(editor.editTitle.value).toBe('newer')
      editor.editArtist.value = 'me'
      await editor.saveEditInfo()
      expect(sent()).toMatchObject({ title: 'newer', artist: 'me', syncPayload: { customName: 'newer', customArtist: 'me' } })
      expect(mocks.player.currentTrack).toMatchObject({ title: 'newer', artist: 'me' })
      // 写成以后就不再记着
      mocks.player.currentTrack = stored()
      editor.openEditInfo()
      expect(editor.editTitle.value).toBe('mine')
    })

    it('restores what was to be restored', async () => {
      const editor = await replayedAfter(form => form.restoreInfo())
      expect(editor.editTitle.value).toBe('own')
      await editor.saveEditInfo()
      expect(sent()).toMatchObject({ title: 'own', syncPayload: { customName: null, originalName: null } })
      expect(mocks.player.currentTrack!.title).toBe('own')
    })

    it('keeps the title when a failed restore is saved again without playing the song anew', async () => {
      const editor = await replayedAfter(async () => {})
      vi.mocked(persistTrackSyncPayload).mockReset().mockResolvedValueOnce(null)
      await editor.restoreInfo()
      editor.openEditInfo()
      await editor.saveEditInfo()
      expect(sent()).toMatchObject({ title: 'own', syncPayload: { customName: null } })
      expect(mocks.player.currentTrack!.title).toBe('own')
    })

    it('prefers what is typed now', async () => {
      const editor = await replayedAfter((form) => { form.editTitle.value = 'newer'; return form.saveEditInfo() })
      editor.editTitle.value = 'mine'
      await editor.saveEditInfo()
      expect(sent()).toMatchObject({ title: 'mine', syncPayload: { customName: 'mine' } })
    })
  })

  it('does not apply a search result found for the previous song', async () => {
    const editor = useTrackInfoEditing(context())
    editor.openInfoSearch()
    editor.applySearchResult({ id: 'netease:1', title: 'found', artist: 'artist' })
    switchTo('b')
    await editor.confirmApplySearchResult()
    expect(mocks.player.saveCustomTrackInfo).not.toHaveBeenCalled()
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

  it('names the parts that were not edited, and which of them were only shown', async () => {
    const stored = { matchedLyric: '[00:01.00]a', matchedRomanizedLyric: 'a' }
    const keeps = async (payload: Record<string, string>, edit: (editor: ReturnType<typeof useLyricsEditing>) => void) => {
      mocks.player.currentTrack = { id: 'a', title: 'a', syncPayload: payload } as never
      const editor = useLyricsEditing(context())
      editor.openLyricsEditor()
      edit(editor)
      await editor.applyLyricsFromEditor()
      return commitLyricsToTrack.mock.lastCall?.[5]
    }
    expect(await keeps(stored, (editor) => { editor.lyricsEditorText.value = '[00:01.00]b' })).toEqual({ keeps: ['translated', 'romanized'], shown: [] })
    expect(await keeps(stored, (editor) => { editor.lyricsTranslationEditorText.value = 'b' })).toEqual({ keeps: ['original', 'romanized'], shown: [] })
    expect(await keeps(stored, (editor) => { editor.lyricsRomanizationEditorText.value = '' })).toEqual({ keeps: ['original', 'translated'], shown: [] })
    expect(await keeps({}, (editor) => { editor.lyricsTranslationEditorText.value = 'b' })).toEqual({ keeps: [], shown: ['original', 'romanized'] })
  })

  it('keeps the source of the lyrics, and with it their timing, when only the translation was edited', async () => {
    mocks.player.currentTrack = { id: 'a', title: 'a', syncPayload: { matchedLyric: '[00:01.00]a', matchedLyricSource: 'QQ_MUSIC' } } as never
    const editor = useLyricsEditing(context())
    editor.openLyricsEditor()
    editor.lyricsTranslationEditorText.value = 'b'
    await editor.applyLyricsFromEditor()
    expect(commitLyricsToTrack.mock.lastCall?.[2]).toBe('QQ_MUSIC')
    editor.openLyricsEditor()
    editor.lyricsEditorText.value = '[00:01.00]b'
    await editor.applyLyricsFromEditor()
    expect(commitLyricsToTrack.mock.lastCall?.[2]).toBe('LOCAL_EDIT')
  })

  it('does not take a transliteration it filled in itself for an edit', async () => {
    mocks.player.currentTrack = { id: 'netease:1', title: 'a', syncPayload: { matchedLyric: '[00:01.00]a' } } as never
    romanization.mockResolvedValueOnce('[00:01.00]filled in')
    const editor = useLyricsEditing({
      ...context(), moreSheetView: ref('lyrics-editor'), editableLyricsOfCurrentTrack: () => ({ original: '[00:01.00]a', translation: '', romanization: '' }),
    } as NowPlayingSheetContext)
    editor.openLyricsEditor()
    await flushPromises()
    expect(editor.lyricsRomanizationEditorText.value).toContain('filled in')
    editor.lyricsTranslationEditorText.value = 'b'
    await editor.applyLyricsFromEditor()
    expect(commitLyricsToTrack.mock.lastCall?.[5]).toMatchObject({ shown: ['romanized'] })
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
