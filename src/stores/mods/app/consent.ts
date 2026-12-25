// 没法撤销的事，应用自己问用户时写的话。模组写的字不会出现在这里
import i18n from '@/i18n'
import type { ModAsk } from '@/modules/mods/host'
import type { TrackInfo } from '@/types/track'
import { needAgreement } from './questions'

const MAX_SHOWN = 30

const t = (key: string, args: unknown[] = []): string => i18n.global.t(key, args)

/** 列出是哪些歌，太多时只写还有几首 */
export function songLines(songs: readonly TrackInfo[]): string {
  const lines = songs.slice(0, MAX_SHOWN).map(({ title, artist }) => [title, artist].filter(Boolean).join(' - '))
  if (songs.length > MAX_SHOWN) lines.push(t('mods.consent_more', [songs.length - MAX_SHOWN]))
  return lines.join('\n')
}

function agree(ask: ModAsk, title: string, confirm: string, note: string, songs: readonly TrackInfo[] = []): Promise<void> {
  const message = [note, songLines(songs)].filter(Boolean).join('\n\n')
  return needAgreement({ modId: ask.modId, modName: ask.modName, title, message, confirm }, ask.signal)
}

export const agreeToDeletePlaylist = (ask: ModAsk, name: string, count: number): Promise<void> =>
  agree(ask, t('mods.consent_delete_playlist', [name]), t('common.delete'), t('mods.consent_delete_playlist_note', [count]))

export const agreeToDownload = (ask: ModAsk, songs: readonly TrackInfo[]): Promise<void> =>
  agree(ask, t('mods.consent_start_downloads', [songs.length]), t('mods.consent_download'), '', songs)

export const agreeToDeleteDownloads = (ask: ModAsk, songs: readonly TrackInfo[]): Promise<void> =>
  agree(ask, t('mods.consent_delete_downloads', [songs.length]), t('common.delete'), t('mods.consent_delete_downloads_note'), songs)

/** 从平台账号里移出。`playlist` 为空是取消喜欢 */
export function agreeToRemove(ask: ModAsk, platform: string, playlist: string | null, songs: readonly TrackInfo[]): Promise<void> {
  const title = playlist !== null ? t('mods.removal_playlist', [playlist, songs.length])
    : songs.length === 1 ? t('mods.removal_liked') : t('mods.removal_liked_songs', [songs.length])
  return agree(ask, title, t('mods.removal_confirm'), t('mods.removal_note', [platform]), songs)
}
