// 媒体库顶部标签的自定义顺序（对齐 Android LibraryTab.storageKey / libraryTabDisplayOrder）

/**
 * 持久化用的稳定标识，与 Android 的 storageKey 一致（downloads 只有桌面端有）。
 * 数组顺序就是默认顺序。改名会让用户存过的顺序失效，只能新增
 */
export const LIBRARY_TAB_KEYS = ['local', 'favorite', 'my_music', 'downloads', 'netease', 'bilibili', 'youtube_music'] as const
export type LibraryTabKey = typeof LIBRARY_TAB_KEYS[number]

// 路由 query.tab 沿用旧取值，netease_playlists / netease_albums 都落到网易云标签
const QUERY_TAB_KEYS: Record<string, LibraryTabKey> = {
  local: 'local',
  favorites: 'favorite',
  servers: 'my_music',
  downloads: 'downloads',
  netease: 'netease',
  netease_playlists: 'netease',
  netease_albums: 'netease',
  bilibili_favorites: 'bilibili',
  youtube_playlists: 'youtube_music',
}

export function isLibraryTabKey(value: unknown): value is LibraryTabKey {
  return typeof value === 'string' && (LIBRARY_TAB_KEYS as readonly string[]).includes(value)
}

export function libraryTabFromQuery(value: unknown): LibraryTabKey | null {
  return typeof value === 'string' && Object.prototype.hasOwnProperty.call(QUERY_TAB_KEYS, value)
    ? QUERY_TAB_KEYS[value]
    : null
}

function knownKeys(value: unknown): LibraryTabKey[] {
  if (!Array.isArray(value)) return []
  const keys: LibraryTabKey[] = []
  for (const item of value) {
    const key = typeof item === 'string' ? item.trim() : item
    if (isLibraryTabKey(key) && !keys.includes(key)) keys.push(key)
  }
  return keys
}

/** 展示顺序：存过的标签排前面，其余按默认顺序补在后面，以后新增的标签不会因为存过旧顺序而消失 */
export function libraryTabDisplayOrder(saved: unknown): LibraryTabKey[] {
  const custom = knownKeys(saved)
  return [...custom, ...LIBRARY_TAB_KEYS.filter(key => !custom.includes(key))]
}

/**
 * 规整要保存的顺序：只留认得的标签并去重。
 * 展示出来和默认顺序一样时存空数组，表示跟随默认，以后默认顺序调整也能跟上
 */
export function normalizeLibraryTabOrder(value: unknown): LibraryTabKey[] {
  const keys = knownKeys(value)
  const display = libraryTabDisplayOrder(keys)
  return display.every((key, index) => key === LIBRARY_TAB_KEYS[index]) ? [] : keys
}

/** 把标签挪到展示顺序的第 toIndex 位，返回要保存的顺序；位置没变时返回 null */
export function moveLibraryTab(saved: unknown, key: LibraryTabKey, toIndex: number): LibraryTabKey[] | null {
  const display = libraryTabDisplayOrder(saved)
  const from = display.indexOf(key)
  const target = Math.min(Math.max(Math.trunc(toIndex), 0), display.length - 1)
  if (from < 0 || !Number.isFinite(toIndex) || from === target) return null
  display.splice(from, 1)
  display.splice(target, 0, key)
  return normalizeLibraryTabOrder(display)
}

/** 拖拽松手：把 fromKey 放到 toKey 的前面或后面 */
export function dropLibraryTab(
  saved: unknown,
  fromKey: LibraryTabKey,
  toKey: LibraryTabKey,
  position: 'before' | 'after',
): LibraryTabKey[] | null {
  const rest = libraryTabDisplayOrder(saved).filter(key => key !== fromKey)
  const anchor = rest.indexOf(toKey)
  if (anchor < 0) return null
  return moveLibraryTab(saved, fromKey, position === 'before' ? anchor : anchor + 1)
}
