import { computed, nextTick, ref, type Ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useToastStore } from '@/stores/toast'
import { useSettingsStore } from '@/stores/settings'
import {
  exportPlaylistM3u,
  importM3uPlaylists,
  type M3uExportResult,
  type M3uImportSummary,
} from '@/modules/library/m3uPlaylists'
import {
  createContextMenuItem,
  type ContextMenuActionItem,
  type ContextMenuItem,
} from '@/utils/contextMenu'
import { createLogger } from '@/utils/logger'
import { runPageWork } from '@/modules/persistence/pageWork'
import { deletablePlaylistIds, isProtectedPlaylist, type LocalPlaylistSummary } from './libraryPlaylists'
import type { LocalPlaylistsState } from './useLocalPlaylists'

const log = createLogger('library-view')

export interface PlaylistActionsIpc {
  createPlaylist: (name: string) => Promise<unknown>
  renamePlaylist: (id: number, name: string) => Promise<unknown>
  deletePlaylist: (id: number) => Promise<unknown>
  /** 默认走 m3uPlaylists 模块；测试里替换 */
  importM3u?: (paths: string[], nameTemplate: string | null) => Promise<M3uImportSummary>
  exportM3u?: (id: number, name: string, dialogTitle: string) => Promise<M3uExportResult | null>
}

interface FocusableInput {
  focus: () => void
}

export interface PlaylistActionsOptions {
  ipc: PlaylistActionsIpc
  local: LocalPlaylistsState
  /** 对话框打开后要聚焦的输入框（模板 ref） */
  createInputRef: Ref<FocusableInput | undefined>
  renameInputRef: Ref<FocusableInput | undefined>
}

/** 本地歌单的新建 / 重命名 / 删除 / 批量删除对话框与行菜单，以及 M3U 导入导出（#101） */
export function usePlaylistActions(options: PlaylistActionsOptions) {
  const { ipc, local, createInputRef, renameInputRef } = options
  const {
    playlists,
    filteredPlaylists,
    isMultiSelectMode,
    selectedPlaylists,
    enterMultiSelect,
    exitMultiSelect,
    togglePlaylistSelection,
    loadPlaylists,
  } = local
  const { t } = useI18n()
  const toast = useToastStore()
  const settings = useSettingsStore()
  const importM3u = ipc.importM3u ?? ((paths: string[], nameTemplate: string | null) => importM3uPlaylists(paths, nameTemplate))
  const exportM3u = ipc.exportM3u ?? exportPlaylistM3u

  // M3 Dialog 创建播放列表
  const showCreateDialog = ref(false)
  const newPlaylistName = ref('')
  // 建成后不放开，到下次打开窗口再重置：收起动画期间按钮仍点得到，会再建一个
  let creating = false

  function openCreateDialog() {
    newPlaylistName.value = ''
    creating = false
    showCreateDialog.value = true
    void nextTick(() => createInputRef.value?.focus())
  }

  async function confirmCreate() {
    if (creating || !newPlaylistName.value.trim()) return
    creating = true
    try {
      await ipc.createPlaylist(newPlaylistName.value.trim())
      showCreateDialog.value = false
      await loadPlaylists()
    } catch (e) {
      creating = false
      log.error('Create playlist failed:', e)
      toast.error(t('library.create_playlist_failed'))
    }
  }

  // 上下文菜单
  const contextMenu = ref<{ show: boolean; x: number; y: number; playlist: LocalPlaylistSummary | null }>({
    show: false, x: 0, y: 0, playlist: null,
  })

  function openContextMenu(e: MouseEvent, pl: LocalPlaylistSummary) {
    if (isProtectedPlaylist(pl)) return
    const btn = e.currentTarget as HTMLElement
    const rect = btn.getBoundingClientRect()
    let x = rect.left - 204
    if (x < 8) x = rect.right + 4
    contextMenu.value = { show: true, x, y: rect.top, playlist: pl }
  }

  // 行上右键：菜单在光标处弹出（复用 ContextMenu 的边缘翻转与重定位）
  function openPlaylistContextMenu(e: MouseEvent, pl: LocalPlaylistSummary) {
    if (isMultiSelectMode.value) {
      togglePlaylistSelection(pl.id)
      return
    }
    if (isProtectedPlaylist(pl)) return
    contextMenu.value = { show: true, x: e.clientX, y: e.clientY, playlist: pl }
  }

  function closeContextMenu() {
    contextMenu.value.show = false
  }

  // 删除确认
  const showDeleteDialog = ref(false)
  const deleteTarget = ref<LocalPlaylistSummary | null>(null)

  function requestDelete(pl: LocalPlaylistSummary) {
    closeContextMenu()
    deleteTarget.value = pl
    showDeleteDialog.value = true
  }

  async function confirmDelete() {
    if (!deleteTarget.value) return
    try {
      await ipc.deletePlaylist(deleteTarget.value.id)
      showDeleteDialog.value = false
      deleteTarget.value = null
      await loadPlaylists()
    } catch (e) {
      log.error('Delete playlist failed:', e)
      toast.error(t('library.delete_playlist_failed'))
    }
  }

  // 重命名
  const showRenameDialog = ref(false)
  const renameTarget = ref<LocalPlaylistSummary | null>(null)
  const renameValue = ref('')

  function requestRename(pl: LocalPlaylistSummary) {
    closeContextMenu()
    renameTarget.value = pl
    renameValue.value = pl.name
    showRenameDialog.value = true
    void nextTick(() => renameInputRef.value?.focus())
  }

  const playlistMenuItems = computed<ContextMenuItem[]>(() => {
    const playlist = contextMenu.value.playlist
    return [
      createContextMenuItem(t('common.multi_select'), { id: 'select', icon: 'checklist' }),
      createContextMenuItem(t('library.rename_playlist'), { id: 'rename', icon: 'edit' }),
      createContextMenuItem(t('library.export_m3u'), { id: 'export_m3u', icon: 'ios_share' }),
      createContextMenuItem(t('library.delete_playlist'), {
        id: 'delete',
        icon: 'delete',
        danger: true,
        disabled: !playlist || isProtectedPlaylist(playlist),
      }),
    ]
  })

  function handlePlaylistMenuClick(item: ContextMenuActionItem) {
    const playlist = contextMenu.value.playlist
    if (!playlist) return

    switch (item.id) {
      case 'select':
        closeContextMenu()
        enterMultiSelect(playlist)
        break
      case 'rename':
        requestRename(playlist)
        break
      case 'export_m3u':
        closeContextMenu()
        void exportPlaylist(playlist)
        break
      case 'delete':
        requestDelete(playlist)
        break
    }
  }

  async function confirmRename() {
    if (!renameTarget.value || !renameValue.value.trim()) return
    try {
      await ipc.renamePlaylist(renameTarget.value.id, renameValue.value.trim())
      showRenameDialog.value = false
      renameTarget.value = null
      await loadPlaylists()
    } catch (e) {
      log.error('Rename playlist failed:', e)
      toast.error(t('library.rename_playlist_failed'))
    }
  }

  // M3U / M3U8：拖进来或从文件选择导入为新歌单，行菜单导出
  const importingM3u = ref(false)
  const queuedM3u: string[] = []

  /** 正在导入时再拖进来或选中的文件排队，前一批完成后接着导入 */
  async function importPlaylistFiles(paths: string[]) {
    if (!paths.length) return
    queuedM3u.push(...paths)
    if (importingM3u.value) {
      toast.show(t('library.m3u_import_queued'))
      return
    }
    importingM3u.value = true
    try {
      await runPageWork(async () => {
        while (queuedM3u.length) await importM3uBatch(queuedM3u.splice(0))
      })
    } finally {
      importingM3u.value = false
    }
  }

  async function importM3uBatch(paths: string[]) {
    try {
      await reportM3uImport(await importM3u(paths, settings.downloadNameTemplate || null))
    } catch (e) {
      // 这一批出错不能挡住后面排队的文件
      log.error('Import M3U failed:', e)
      toast.error(t('library.m3u_import_failed', { name: 'M3U' }))
    }
  }

  async function reportM3uImport(summary: M3uImportSummary) {
    const notes = [
      summary.missing ? t('library.m3u_import_missing', { count: summary.missing }, summary.missing) : '',
      summary.unsupported ? t('library.m3u_import_unsupported', { count: summary.unsupported }, summary.unsupported) : '',
    ].filter(Boolean)
    if (summary.playlists) {
      toast.success([t('library.m3u_imported', { playlists: summary.playlists, count: summary.added }, summary.added), ...notes].join(' · '), 5000)
      await loadPlaylists()
    }
    // 没导完整要单独提醒并留在通知里，不能只显示导入成功
    if (summary.omitted) toast.error(t('library.m3u_import_omitted', { count: summary.omitted }, summary.omitted), 5000)
    for (const name of summary.empty) toast.error([t('library.m3u_import_empty', { name }), ...notes].join(' · '), 5000)
    for (const name of summary.failed) toast.error(t('library.m3u_import_failed', { name }))
  }

  async function pickPlaylistFiles() {
    try {
      const { open } = await import('@tauri-apps/plugin-dialog')
      const picked = await open({
        title: t('library.import_m3u'),
        multiple: true,
        filters: [{ name: 'M3U / M3U8', extensions: ['m3u', 'm3u8'] }],
      })
      const paths = picked === null ? [] : Array.isArray(picked) ? picked : [picked]
      await importPlaylistFiles(paths)
    } catch (e) {
      log.error('Import M3U failed:', e)
      toast.error(t('library.m3u_import_failed', { name: 'M3U' }))
    }
  }

  async function exportPlaylist(pl: LocalPlaylistSummary) {
    try {
      const result = await exportM3u(pl.id, pl.name, t('library.export_m3u'))
      if (!result) return
      if (!result.written) {
        toast.error(t('library.m3u_export_nothing'), 5000)
        return
      }
      const skipped = result.skippedOnline
        ? ` · ${t('library.m3u_export_skipped_online', { count: result.skippedOnline }, result.skippedOnline)}`
        : ''
      toast.success(`${t('library.m3u_exported', { count: result.written }, result.written)}${skipped}`, 5000)
    } catch (e) {
      log.error('Export M3U failed:', e)
      toast.error(t('library.m3u_export_failed'))
    }
  }

  // 批量删除确认
  const showBatchDeleteDialog = ref(false)

  function requestDeleteSelected() {
    if (selectedPlaylists.value.size === 0) return
    showBatchDeleteDialog.value = true
  }

  async function confirmDeleteSelected() {
    const ids = deletablePlaylistIds(selectedPlaylists.value, filteredPlaylists.value, playlists.value)
    try {
      await runPageWork(async () => {
        for (const id of ids) await ipc.deletePlaylist(id)
      })
      showBatchDeleteDialog.value = false
      exitMultiSelect()
      await loadPlaylists()
    } catch (e) {
      log.error('Batch delete playlists failed:', e)
      toast.error(t('library.delete_playlist_failed'))
      await loadPlaylists()
    }
  }

  return {
    showCreateDialog,
    newPlaylistName,
    openCreateDialog,
    confirmCreate,
    contextMenu,
    openContextMenu,
    openPlaylistContextMenu,
    showDeleteDialog,
    deleteTarget,
    confirmDelete,
    showRenameDialog,
    renameTarget,
    renameValue,
    playlistMenuItems,
    handlePlaylistMenuClick,
    confirmRename,
    showBatchDeleteDialog,
    requestDeleteSelected,
    confirmDeleteSelected,
    importingM3u,
    importPlaylistFiles,
    pickPlaylistFiles,
    exportPlaylist,
  }
}
