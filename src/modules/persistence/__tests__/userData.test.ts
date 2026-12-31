import { beforeEach, expect, it, vi } from 'vitest'
import { preloadedUserData, preloadUserData } from '@/modules/persistence/userData'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'

const answers = vi.hoisted(() => new Map<string, unknown>())
vi.mock('@tauri-apps/api/core', () => ({ invoke: async (command: string) => answers.get(command) }))

const snapshot = (done: boolean) => ({
  playbackState: null, history: { entries: [], deletions: [] }, lyricOffsets: {},
  migrated: { playbackState: done, history: done, lyricOffsets: done, dislikedSongs: done },
})

beforeEach(() => answers.clear())

it('keeps the name of a damaged database through the import that every new database goes through', async () => {
  answers.set('load_user_data_snapshot', { ...snapshot(false), damagedDatabase: 'neri_user_data.db.corrupt-1' })
  answers.set('import_legacy_user_data', snapshot(true))
  await preloadUserData(new MemoryStorage())
  expect(preloadedUserData()).toMatchObject({ damagedDatabase: 'neri_user_data.db.corrupt-1', migrated: { history: true } })
})

it('has nothing to say about a healthy database', async () => {
  answers.set('load_user_data_snapshot', snapshot(true))
  await preloadUserData(new MemoryStorage())
  expect(preloadedUserData()).toEqual(snapshot(true))
})
