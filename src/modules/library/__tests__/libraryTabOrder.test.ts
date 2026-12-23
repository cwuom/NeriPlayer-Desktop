import { describe, expect, it } from 'vitest'
import {
  LIBRARY_TAB_KEYS,
  dropLibraryTab,
  isLibraryTabKey,
  libraryTabDisplayOrder,
  libraryTabFromQuery,
  moveLibraryTab,
  normalizeLibraryTabOrder,
} from '../libraryTabOrder'

describe('libraryTabDisplayOrder', () => {
  it('keeps the default order when nothing is saved', () => {
    expect(libraryTabDisplayOrder([])).toEqual([...LIBRARY_TAB_KEYS])
    expect(libraryTabDisplayOrder(undefined)).toEqual([...LIBRARY_TAB_KEYS])
  })

  it('puts saved tabs first and appends the rest in default order', () => {
    expect(libraryTabDisplayOrder(['favorite', 'bilibili', 'unknown', 'favorite', ' local '])).toEqual([
      'favorite', 'bilibili', 'local', 'my_music', 'downloads', 'netease', 'youtube_music',
    ])
  })

  it('ignores tabs other platforms know but the desktop has no page for', () => {
    // Android 的 qqmusic 没有对应页面，混在里面不影响其余标签
    expect(libraryTabDisplayOrder(['qqmusic', 'my_music', 'youtube_music']).slice(0, 2)).toEqual(['my_music', 'youtube_music'])
  })
})

describe('normalizeLibraryTabOrder', () => {
  it('drops unknown, duplicated and non-string entries', () => {
    expect(normalizeLibraryTabOrder(['netease', 42, 'netease', null, 'x', 'favorite'])).toEqual(['netease', 'favorite'])
  })

  it('stores an empty order when the result matches the default order', () => {
    expect(normalizeLibraryTabOrder([...LIBRARY_TAB_KEYS])).toEqual([])
    expect(normalizeLibraryTabOrder(['local', 'favorite'])).toEqual([])
  })

  it('treats anything but an array as not customized', () => {
    expect(normalizeLibraryTabOrder('favorite,local')).toEqual([])
    expect(normalizeLibraryTabOrder({ 0: 'favorite' })).toEqual([])
  })
})

describe('moveLibraryTab', () => {
  it('moves a tab to the requested display position', () => {
    expect(moveLibraryTab([], 'favorite', 0)).toEqual([
      'favorite', 'local', 'my_music', 'downloads', 'netease', 'bilibili', 'youtube_music',
    ])
    expect(moveLibraryTab(['favorite'], 'local', 6)).toEqual([
      'favorite', 'my_music', 'downloads', 'netease', 'bilibili', 'youtube_music', 'local',
    ])
  })

  it('clamps the target and returns null when nothing changes', () => {
    expect(moveLibraryTab([], 'local', -3)).toBeNull()
    expect(moveLibraryTab([], 'youtube_music', 99)).toBeNull()
    expect(moveLibraryTab([], 'netease', Number.NaN)).toBeNull()
  })

  it('falls back to following the default once the default order is restored', () => {
    expect(moveLibraryTab(['favorite'], 'favorite', 1)).toEqual([])
  })
})

describe('dropLibraryTab', () => {
  it('inserts before or after the drop target', () => {
    expect(dropLibraryTab([], 'bilibili', 'local', 'before')?.slice(0, 2)).toEqual(['bilibili', 'local'])
    expect(dropLibraryTab([], 'local', 'netease', 'after')).toEqual([
      'favorite', 'my_music', 'downloads', 'netease', 'local', 'bilibili', 'youtube_music',
    ])
  })

  it('ignores drops onto itself or no-op positions', () => {
    expect(dropLibraryTab([], 'local', 'local', 'after')).toBeNull()
    expect(dropLibraryTab([], 'favorite', 'my_music', 'before')).toBeNull()
  })
})

describe('library tab keys', () => {
  it('maps every route query alias to a tab, including the old NetEase sub tabs', () => {
    expect(libraryTabFromQuery('favorites')).toBe('favorite')
    expect(libraryTabFromQuery('netease_albums')).toBe('netease')
    expect(libraryTabFromQuery('netease_playlists')).toBe('netease')
    expect(libraryTabFromQuery('bilibili_favorites')).toBe('bilibili')
    expect(libraryTabFromQuery('servers')).toBe('my_music')
    expect(libraryTabFromQuery('youtube_playlists')).toBe('youtube_music')
    expect(libraryTabFromQuery('toString')).toBeNull()
    expect(libraryTabFromQuery(['local'])).toBeNull()
  })

  it('uses unique storage keys so saved orders cannot collide', () => {
    expect(new Set(LIBRARY_TAB_KEYS).size).toBe(LIBRARY_TAB_KEYS.length)
    expect(LIBRARY_TAB_KEYS.every(isLibraryTabKey)).toBe(true)
    // 与 Android 的 storageKey 一致，同步过来的顺序才认得
    expect(isLibraryTabKey('my_music')).toBe(true)
    expect(isLibraryTabKey('qqmusic')).toBe(false)
  })
})
