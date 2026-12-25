// 每一项权限的风险、图标和说明，以及安装时默认勾哪些。风险和后端 permissions.rs、Android 一致
import type { InstalledMod, ModManifest, ModPermissionId, ModPreview } from '../types'

export type ModRisk = 'high' | 'medium' | 'low'

interface PermissionLook {
  risk: ModRisk
  icon: string
  title: string
  about: string
}

const look = (risk: ModRisk, icon: string, title: string, about: string): PermissionLook => ({ risk, icon, title, about })

const LOOKS: Record<ModPermissionId, PermissionLook> = {
  network: look('medium', 'language', 'mods.permission_network', 'mods.permission_network_desc'),
  'network.lan': look('high', 'router', 'mods.permission_lan', 'mods.permission_lan_desc'),
  storage: look('low', 'save', 'mods.permission_storage', 'mods.permission_storage_desc'),
  source: look('medium', 'library_music', 'mods.permission_source', 'mods.permission_source_desc'),
  account: look('high', 'account_circle', 'mods.permission_account', 'mods.permission_account_desc'),
  'player.read': look('medium', 'equalizer', 'mods.permission_player_read', 'mods.permission_player_read_desc'),
  'audio.read': look('medium', 'graphic_eq', 'mods.permission_audio_read', 'mods.permission_audio_read_desc'),
  'player.control': look('medium', 'play_circle', 'mods.permission_player_control', 'mods.permission_player_control_desc'),
  'playback.modify': look('high', 'swap_horiz', 'mods.permission_playback', 'mods.permission_playback_desc'),
  'audio.effects': look('medium', 'graphic_eq', 'mods.permission_audio', 'mods.permission_audio_desc'),
  'lyrics.modify': look('low', 'lyrics', 'mods.permission_lyrics', 'mods.permission_lyrics_desc'),
  'search.modify': look('medium', 'manage_search', 'mods.permission_search', 'mods.permission_search_desc'),
  'lists.modify': look('medium', 'sort', 'mods.permission_lists', 'mods.permission_lists_desc'),
  'metadata.modify': look('medium', 'sell', 'mods.permission_metadata', 'mods.permission_metadata_desc'),
  downloads: look('medium', 'download', 'mods.permission_downloads', 'mods.permission_downloads_desc'),
  'library.read': look('medium', 'queue_music', 'mods.permission_library_read', 'mods.permission_library_read_desc'),
  'library.write': look('high', 'playlist_add', 'mods.permission_library_write', 'mods.permission_library_write_desc'),
  'platform.read': look('high', 'cloud_queue', 'mods.permission_platform_read', 'mods.permission_platform_read_desc'),
  'platform.write': look('high', 'cloud_upload', 'mods.permission_platform_write', 'mods.permission_platform_write_desc'),
  server: look('high', 'dns', 'mods.permission_server', 'mods.permission_server_desc'),
  'server.lan': look('high', 'lan', 'mods.permission_server_lan', 'mods.permission_server_lan_desc'),
  'ui.menu': look('low', 'more_horiz', 'mods.permission_menu', 'mods.permission_menu_desc'),
  'ui.toast': look('low', 'notifications', 'mods.permission_toast', 'mods.permission_toast_desc'),
  'ui.dialog': look('low', 'chat_bubble', 'mods.permission_dialog', 'mods.permission_dialog_desc'),
  'ui.share': look('medium', 'share', 'mods.permission_share', 'mods.permission_share_desc'),
  'ui.background': look('low', 'wallpaper', 'mods.permission_background', 'mods.permission_background_desc'),
  'ui.effect': look('low', 'auto_awesome', 'mods.permission_effect', 'mods.permission_effect_desc'),
  'ui.icon': look('low', 'emoji_symbols', 'mods.permission_icon', 'mods.permission_icon_desc'),
  'ui.theme': look('low', 'palette', 'mods.permission_theme', 'mods.permission_theme_desc'),
  'ui.text': look('high', 'text_fields', 'mods.permission_text', 'mods.permission_text_desc'),
  'history.read': look('high', 'history', 'mods.permission_history_read', 'mods.permission_history_read_desc'),
  'downloads.read': look('medium', 'download_done', 'mods.permission_downloads_read', 'mods.permission_downloads_read_desc'),
  'downloads.write': look('high', 'file_download', 'mods.permission_downloads_write', 'mods.permission_downloads_write_desc'),
  'ui.vibrate': look('low', 'vibration', 'mods.permission_vibrate', 'mods.permission_vibrate_desc'),
  'ui.sound': look('low', 'notifications_active', 'mods.permission_sound', 'mods.permission_sound_desc'),
  'player.volume': look('medium', 'volume_up', 'mods.permission_volume', 'mods.permission_volume_desc'),
  'device.state': look('low', 'computer', 'mods.permission_device', 'mods.permission_device_desc'),
  'history.modify': look('low', 'history', 'mods.permission_history', 'mods.permission_history_desc'),
  'ui.gesture': look('high', 'touch_app', 'mods.permission_gesture', 'mods.permission_gesture_desc'),
  'ui.page': look('low', 'web_asset', 'mods.permission_page', 'mods.permission_page_desc'),
  'ui.bar': look('low', 'view_compact', 'mods.permission_bar', 'mods.permission_bar_desc'),
  'ui.home': look('high', 'home', 'mods.permission_home', 'mods.permission_home_desc'),
}

/** 电脑上没有这些能力，允许了也不起作用 */
const PHONE_ONLY = new Set<ModPermissionId>(['ui.vibrate', 'ui.gesture', 'audio.effects', 'server', 'server.lan'])

const KNOWN = new Set(Object.keys(LOOKS))
const ANY_HOST = '*'

export const isPermission = (id: string): id is ModPermissionId => KNOWN.has(id)
export const isPhoneOnly = (id: ModPermissionId): boolean => PHONE_ONLY.has(id)
export const permissionLook = (id: ModPermissionId): PermissionLook => LOOKS[id]
export const requestedPermissions = (manifest: ModManifest): ModPermissionId[] => manifest.permissions.filter(isPermission)
export const reachesAnyHost = (hosts: readonly string[]): boolean => hosts.includes(ANY_HOST)

/** `hosts` 只影响联网这一项的说明 */
export function permissionAbout(id: ModPermissionId, hosts: readonly string[]): string {
  if (id !== 'network') return LOOKS[id].about
  if (!hosts.length) return 'mods.permission_network_desc_server'
  return reachesAnyHost(hosts) ? 'mods.permission_network_desc_any' : LOOKS.network.about
}

/** 能访问任意网址的联网权限按高风险提示 */
export const permissionRisk = (manifest: ModManifest, id: ModPermissionId): ModRisk =>
  id === 'network' && reachesAnyHost(manifest.networkHosts) ? 'high' : LOOKS[id].risk

/** 分成“需要留意”和“一般权限”两组，先看重要的 */
export function permissionGroups(manifest: ModManifest): { risky: ModPermissionId[], ordinary: ModPermissionId[] } {
  const requested = requestedPermissions(manifest)
  const risky = (id: ModPermissionId) => permissionRisk(manifest, id) === 'high'
  return { risky: requested.filter(risky), ordinary: requested.filter(id => !risky(id)) }
}

/** 这几项等真的用到时再问 */
const ASKED_WHEN_USED = new Set<ModPermissionId>(['ui.vibrate', 'ui.sound', 'player.volume', 'downloads.read'])

/** 高风险的不替用户勾。更新时沿用原来的选择，新增的一律不勾。洛雪脚本缺一项就不能用，默认都勾上 */
export function defaultGrants(preview: ModPreview): ModPermissionId[] {
  const { manifest } = preview
  const requested = requestedPermissions(manifest)
  if (preview.installedVersion !== null) {
    return requested.filter(id => preview.granted.includes(id) && !preview.newPermissions.includes(id))
  }
  if (manifest.kind === 'lx') return requested
  return requested.filter(id => !ASKED_WHEN_USED.has(id) && permissionRisk(manifest, id) !== 'high')
}

const CAPABILITIES = new Set<ModPermissionId>([
  'source', 'playback.modify', 'lyrics.modify', 'search.modify', 'lists.modify', 'metadata.modify', 'downloads',
  'library.write', 'platform.write', 'server', 'ui.menu', 'audio.effects', 'ui.gesture', 'ui.background', 'ui.effect',
  'ui.icon', 'ui.theme', 'ui.text', 'history.read', 'downloads.write', 'ui.page', 'ui.bar', 'ui.home',
])

/** 列表里用小图标说明它带来了什么。联网、保存数据这类手段不算功能 */
export const capabilitiesOf = (mod: InstalledMod): ModPermissionId[] =>
  requestedPermissions(mod.manifest).filter(id => CAPABILITIES.has(id) && mod.grants.includes(id))

export interface MutedWish {
  key: string
  permission: ModPermissionId | null
  /** 模组自己的开关，名字是模组写的 */
  setting: string
}

const SETTING_WISH = 'setting:'

/** 用户选了“不再提示”的那些。更新以后去掉了的不再列出来 */
export function mutedWishes(mod: InstalledMod): MutedWish[] {
  return mod.muted.flatMap((key): MutedWish[] => {
    if (key.startsWith(SETTING_WISH)) {
      const setting = mod.manifest.settings.find(({ key: name }) => name === key.slice(SETTING_WISH.length))
      return setting ? [{ key, permission: null, setting: setting.title }] : []
    }
    return isPermission(key) && mod.manifest.permissions.includes(key) ? [{ key, permission: key, setting: '' }] : []
  })
}
