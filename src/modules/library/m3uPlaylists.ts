import { invoke } from '@tauri-apps/api/core'

/** M3U / M3U8 歌单的导入导出（#101）。解析和读标签在 Rust 侧，这里只是调用与少量纯函数 */

const PLAYLIST_FILE = /\.m3u8?$/i

export function isPlaylistFile(path: string): boolean {
  return PLAYLIST_FILE.test(path.trim())
}

/** 拖进来的文件里挑出播放列表，保持原顺序并去重 */
export function playlistFiles(paths: readonly string[]): string[] {
  return [...new Set(paths.filter(isPlaylistFile))]
}

export interface M3uImportResult {
  /** 列表里没有可导入的本地音频时不建歌单 */
  playlistId: number | null
  name: string
  added: number
  missing: number
  unsupported: number
  /** 超过单个列表的条目上限、没有导入的条目 */
  omitted: number
}

export interface M3uImportSummary {
  playlists: number
  added: number
  missing: number
  unsupported: number
  omitted: number
  /** 一首本地歌都没找到、没有建歌单的文件名 */
  empty: string[]
  failed: string[]
}

export function importM3uPlaylist(path: string, nameTemplate: string | null): Promise<M3uImportResult> {
  return invoke<M3uImportResult>('import_m3u_playlist', { path, nameTemplate })
}

const fileName = (path: string) => path.split(/[\\/]/).pop() || path

/** 逐个导入：同名歌单按顺序编号，也不会同时读很多文件的标签 */
export async function importM3uPlaylists(paths: readonly string[], nameTemplate: string | null,
  importOne: typeof importM3uPlaylist = importM3uPlaylist): Promise<M3uImportSummary> {
  const summary: M3uImportSummary = { playlists: 0, added: 0, missing: 0, unsupported: 0, omitted: 0, empty: [], failed: [] }
  for (const path of playlistFiles(paths)) {
    try {
      const result = await importOne(path, nameTemplate)
      summary.added += result.added
      summary.missing += result.missing
      summary.unsupported += result.unsupported
      summary.omitted += result.omitted
      if (result.playlistId === null) summary.empty.push(fileName(path))
      else summary.playlists++
    } catch {
      summary.failed.push(fileName(path))
    }
  }
  return summary
}

export interface M3uExportResult {
  written: number
  skippedOnline: number
}

/** 歌单名做文件名：去掉各系统不允许的字符，Windows 不允许结尾的点和空格 */
export function playlistFileName(name: string): string {
  // eslint-disable-next-line no-control-regex
  const cleaned = name.replace(/[<>:"/\\|?*\u0000-\u001f]/g, ' ').replace(/\s+/g, ' ').trim().replace(/[. ]+$/, '')
  return `${cleaned.slice(0, 120) || 'playlist'}.m3u8`
}

/** 弹出保存对话框并导出；取消时返回 null */
export async function exportPlaylistM3u(id: number, name: string, dialogTitle: string): Promise<M3uExportResult | null> {
  const { save } = await import('@tauri-apps/plugin-dialog')
  const path = await save({
    title: dialogTitle,
    defaultPath: playlistFileName(name),
    filters: [{ name: 'M3U8', extensions: ['m3u8', 'm3u'] }],
  })
  if (!path) return null
  return invoke<M3uExportResult>('export_playlist_m3u', { id, name, path })
}
