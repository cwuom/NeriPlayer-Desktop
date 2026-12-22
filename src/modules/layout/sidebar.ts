/** 窗口窄于此宽度时侧栏自动收成图标栏，内容区至少留出约 640px */
export const SIDEBAR_AUTO_RAIL_WIDTH = 900

/** 侧栏可以拖到的宽度范围；再窄歌单名就看不清，再宽会挤占内容 */
export const SIDEBAR_MIN_WIDTH = 188
export const SIDEBAR_MAX_WIDTH = 340
export const SIDEBAR_DEFAULT_WIDTH = 228

const STORAGE_KEY = 'sidebar-collapsed'
const WIDTH_STORAGE_KEY = 'sidebar-width'
const PLAYLISTS_FOLDED_STORAGE_KEY = 'sidebar-playlists-folded'

export function clampSidebarWidth(width: number): number {
  if (!Number.isFinite(width)) return SIDEBAR_DEFAULT_WIDTH
  return Math.round(Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, width)))
}

export function readSidebarWidth(storage: Pick<Storage, 'getItem'> | undefined = globalThis.localStorage): number {
  try {
    const saved = storage?.getItem(WIDTH_STORAGE_KEY)
    return saved ? clampSidebarWidth(Number(saved)) : SIDEBAR_DEFAULT_WIDTH
  } catch {
    return SIDEBAR_DEFAULT_WIDTH
  }
}

export function writeSidebarWidth(width: number, storage: Pick<Storage, 'setItem'> | undefined = globalThis.localStorage): void {
  try {
    storage?.setItem(WIDTH_STORAGE_KEY, String(clampSidebarWidth(width)))
  } catch {
    // 同折叠偏好：存不下只影响下次启动
  }
}

function readFlag(key: string, storage: Pick<Storage, 'getItem'> | undefined): boolean {
  try {
    return storage?.getItem(key) === '1'
  } catch {
    return false
  }
}

function writeFlag(key: string, on: boolean, storage: Pick<Storage, 'setItem'> | undefined): void {
  try {
    storage?.setItem(key, on ? '1' : '0')
  } catch {
    // 隐私模式等存储不可用时只影响偏好记忆，不影响折叠本身
  }
}

export function readSidebarCollapsed(storage: Pick<Storage, 'getItem'> | undefined = globalThis.localStorage): boolean {
  return readFlag(STORAGE_KEY, storage)
}

export function writeSidebarCollapsed(collapsed: boolean, storage: Pick<Storage, 'setItem'> | undefined = globalThis.localStorage): void {
  writeFlag(STORAGE_KEY, collapsed, storage)
}

/** 侧栏里「歌单」这一组是否折叠 */
export function readPlaylistsFolded(storage: Pick<Storage, 'getItem'> | undefined = globalThis.localStorage): boolean {
  return readFlag(PLAYLISTS_FOLDED_STORAGE_KEY, storage)
}

export function writePlaylistsFolded(folded: boolean, storage: Pick<Storage, 'setItem'> | undefined = globalThis.localStorage): void {
  writeFlag(PLAYLISTS_FOLDED_STORAGE_KEY, folded, storage)
}
