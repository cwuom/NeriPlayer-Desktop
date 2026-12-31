import { beforeEach, expect, it, vi } from 'vitest'
import { LEGACY_DISLIKED_SONGS_KEY, LEGACY_HISTORY_KEY, preloadedUserData, preloadUserData } from '@/modules/persistence/userData'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'

const answers = vi.hoisted(() => new Map<string, unknown>())
const imports = vi.hoisted(() => [] as Array<Record<string, unknown>>)
vi.mock('@tauri-apps/api/core', () => ({
  invoke: async (command: string, args: Record<string, unknown>) => {
    if (command === 'import_legacy_user_data') imports.push(args)
    const answer = answers.get(command)
    if (answer instanceof Error) throw answer
    return answer
  },
}))

const snapshot = (done: boolean) => ({
  playbackState: null, history: { entries: [], deletions: [] }, lyricOffsets: {},
  migrated: { playbackState: done, history: done, lyricOffsets: done, dislikedSongs: done },
})

beforeEach(() => {
  answers.clear()
  imports.length = 0
})

it('keeps the name of a damaged database through the import that every new database goes through', async () => {
  answers.set('load_user_data_snapshot', { ...snapshot(false), damagedDatabase: 'neri_user_data.db.corrupt-1' })
  answers.set('import_legacy_user_data', snapshot(true))
  await preloadUserData(new MemoryStorage())
  expect(preloadedUserData()).toMatchObject({ damagedDatabase: 'neri_user_data.db.corrupt-1', migrated: { history: true } })
})

it('keeps the page to restore when old marks are imported again', async () => {
  const trayRestore = { snapshot: { route: '/library' } }
  answers.set('load_user_data_snapshot', { ...snapshot(true), migrated: { ...snapshot(true).migrated, dislikedSongsRemembered: true }, trayRestore })
  answers.set('import_legacy_user_data', snapshot(true))
  await preloadUserData(new MemoryStorage())
  expect(imports).toHaveLength(1)
  expect(preloadedUserData()).toMatchObject({ trayRestore })
})

it('has nothing to say about a healthy database', async () => {
  answers.set('load_user_data_snapshot', snapshot(true))
  await preloadUserData(new MemoryStorage())
  expect(preloadedUserData()).toEqual(snapshot(true))
})

/** 上一版退出后留下的样子：升级后又退回去，那段时间标的歌只写在这里 */
const OLD_LIST = '["netease:2","netease:1"]'

it('imports the marks the old version made after an earlier upgrade', async () => {
  answers.set('load_user_data_snapshot', snapshot(true))
  answers.set('import_legacy_user_data', snapshot(true))
  const storage = new MemoryStorage()
  storage.setItem(LEGACY_DISLIKED_SONGS_KEY, OLD_LIST)
  storage.setItem(LEGACY_HISTORY_KEY, '[{"track":{"id":"netease:9"},"playedAt":5}]')
  await preloadUserData(storage)
  expect(imports).toEqual([{ playbackState: null, history: null, lyricOffsets: null, dislikedSongs: ['netease:2', 'netease:1'] }])
  expect(storage.getItem(LEGACY_DISLIKED_SONGS_KEY)).toBeNull()

  await preloadUserData(storage)
  expect(imports).toHaveLength(1)
})

it('keeps the old list and uses the rest of the database when the marks could not be imported', async () => {
  const loaded = snapshot(true)
  loaded.migrated.dislikedSongs = false
  answers.set('load_user_data_snapshot', snapshot(true))
  answers.set('import_legacy_user_data', loaded)
  const storage = new MemoryStorage()
  storage.setItem(LEGACY_DISLIKED_SONGS_KEY, OLD_LIST)
  expect(await preloadUserData(storage)).toBe(true)
  expect(preloadedUserData()).toEqual(loaded)
  expect(storage.getItem(LEGACY_DISLIKED_SONGS_KEY)).toBe(OLD_LIST)

  answers.set('import_legacy_user_data', new Error('disk full'))
  expect(await preloadUserData(storage)).toBe(true)
  expect(preloadedUserData()).toEqual(loaded)
  expect(storage.getItem(LEGACY_DISLIKED_SONGS_KEY)).toBe(OLD_LIST)
})

it('falls back to the old storage when data that is not in the database yet cannot be imported', async () => {
  answers.set('load_user_data_snapshot', snapshot(false))
  answers.set('import_legacy_user_data', new Error('disk full'))
  const storage = new MemoryStorage()
  storage.setItem(LEGACY_HISTORY_KEY, '[]')
  expect(await preloadUserData(storage)).toBe(false)
  expect(preloadedUserData()).toBeNull()
  expect(storage.getItem(LEGACY_HISTORY_KEY)).toBe('[]')
})

it('tells the database once that the old list is gone', async () => {
  const remembered = snapshot(true)
  answers.set('load_user_data_snapshot', { ...remembered, migrated: { ...remembered.migrated, dislikedSongsRemembered: true } })
  answers.set('import_legacy_user_data', snapshot(true))
  await preloadUserData(new MemoryStorage())
  expect(imports).toEqual([{ playbackState: null, history: null, lyricOffsets: null, dislikedSongs: null }])
})
