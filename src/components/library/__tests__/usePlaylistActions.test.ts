import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import type { M3uImportSummary } from '@/modules/library/m3uPlaylists'
import type { PlaylistActionsOptions } from '../usePlaylistActions'
import { hasPageWork } from '@/modules/persistence/pageWork'

const toast = { show: vi.fn(), success: vi.fn(), error: vi.fn() }
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => toast }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ downloadNameTemplate: '' }) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ error: vi.fn(), warn: vi.fn() }) }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

const { usePlaylistActions } = await import('../usePlaylistActions')

const summary = (patch: Partial<M3uImportSummary> = {}): M3uImportSummary =>
  ({ playlists: 1, added: 2, missing: 0, unsupported: 0, omitted: 0, empty: [], failed: [], ...patch })

function setup(importM3u: (paths: string[]) => Promise<M3uImportSummary>) {
  const loadPlaylists = vi.fn(async () => undefined)
  const ipc = { createPlaylist: vi.fn(), renamePlaylist: vi.fn(), deletePlaylist: vi.fn(), importM3u }
  const actions = usePlaylistActions({
    ipc,
    local: { playlists: ref([]), filteredPlaylists: ref([]), isMultiSelectMode: ref(false), selectedPlaylists: ref(new Set()), loadPlaylists },
    createInputRef: ref(),
    renameInputRef: ref(),
  } as unknown as PlaylistActionsOptions)
  return { actions, loadPlaylists, ipc }
}

describe('M3U import', () => {
  beforeEach(() => vi.clearAllMocks())

  it('queues files dropped during an import and continues after a failed batch', async () => {
    const batches: string[][] = []
    const settle: Array<{ resolve: (value: M3uImportSummary) => void, reject: (error: Error) => void }> = []
    const { actions, loadPlaylists } = setup(paths => {
      batches.push(paths)
      return new Promise((resolve, reject) => settle.push({ resolve, reject }))
    })
    const running = actions.importPlaylistFiles(['/a.m3u'])
    await actions.importPlaylistFiles(['/b.m3u'])
    await actions.importPlaylistFiles(['/c.m3u'])
    expect(batches).toEqual([['/a.m3u']])
    expect(toast.show).toHaveBeenCalledTimes(2)
    expect(toast.show).toHaveBeenCalledWith('library.m3u_import_queued')

    settle[0]!.reject(new Error('ipc'))
    await vi.waitFor(() => expect(batches).toEqual([['/a.m3u'], ['/b.m3u', '/c.m3u']]))
    expect(actions.importingM3u.value).toBe(true)
    expect(hasPageWork()).toBe(true)
    settle[1]!.resolve(summary())
    await running
    expect(actions.importingM3u.value).toBe(false)
    expect(hasPageWork()).toBe(false)
    expect(toast.error).toHaveBeenCalledWith('library.m3u_import_failed')
    expect(toast.success).toHaveBeenCalledTimes(1)
    expect(loadPlaylists).toHaveBeenCalledTimes(1)
  })

  it('says so when entries past the limit were left out', async () => {
    const { actions } = setup(async () => summary({ omitted: 3 }))
    await actions.importPlaylistFiles(['/big.m3u8'])
    expect(toast.success).toHaveBeenCalledTimes(1)
    expect(toast.error).toHaveBeenCalledWith('library.m3u_import_omitted', 5000)
  })

  it('a complete import shows no warning and an empty pick does nothing', async () => {
    const { actions } = setup(async () => summary())
    await actions.importPlaylistFiles([])
    expect(toast.success).not.toHaveBeenCalled()
    await actions.importPlaylistFiles(['/a.m3u'])
    expect(toast.success).toHaveBeenCalledTimes(1)
    expect(toast.error).not.toHaveBeenCalled()
  })
})

describe('creating a playlist', () => {
  it('makes one playlist when Create is pressed again while the dialog closes', async () => {
    const { actions, ipc } = setup(vi.fn())
    actions.openCreateDialog()
    actions.newPlaylistName.value = 'Mix'
    const first = actions.confirmCreate()
    await actions.confirmCreate()
    await first
    // 窗口还在播收起的动画，这时仍点得到
    await actions.confirmCreate()
    expect(ipc.createPlaylist).toHaveBeenCalledTimes(1)

    actions.openCreateDialog()
    actions.newPlaylistName.value = 'Mix 2'
    await actions.confirmCreate()
    expect(ipc.createPlaylist).toHaveBeenLastCalledWith('Mix 2')
  })

  it('can be tried again in the same dialog after a failure', async () => {
    const { actions, ipc } = setup(vi.fn())
    ipc.createPlaylist.mockRejectedValueOnce(new Error('disk full'))
    actions.openCreateDialog()
    actions.newPlaylistName.value = 'Mix'
    await actions.confirmCreate()
    expect(actions.showCreateDialog.value).toBe(true)
    await actions.confirmCreate()
    expect(ipc.createPlaylist).toHaveBeenCalledTimes(2)
    expect(actions.showCreateDialog.value).toBe(false)
  })
})
