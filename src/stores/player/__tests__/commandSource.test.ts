import { ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'

const mocks = vi.hoisted(() => ({ roomId: 'room' as string | null, errors: [] as string[] }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: (message: string) => { mocks.errors.push(message) } }) }))
vi.mock('@/stores/listenTogether', () => ({
  useListenTogetherStore: () => ({ roomId: mocks.roomId, localControlRestriction: null }),
}))

const { createCommandSource } = await import('../commandSource')

const track = (id: string, source: string): TrackInfo => ({
  id, source, title: id, artist: '', album: '', durationMs: 1, coverUrl: '', audioUrl: '',
})
const server = track('subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', 'subsonic')

describe('songs other room members cannot play', () => {
  beforeEach(() => {
    mocks.roomId = 'room'
    mocks.errors = []
  })

  it('keeps music server songs and local files out of a cloud room', () => {
    const { blocksLocalSongInRoom } = createCommandSource(ref(null))
    expect(blocksLocalSongInRoom(server, 'local')).toBe(true)
    expect(blocksLocalSongInRoom(track('local:/a.flac', 'local'), 'local')).toBe(true)
    expect(mocks.errors).toEqual(['server.listen_together_unsupported', 'listen_together.local_playback_blocked'])
  })

  it('leaves everything else alone', () => {
    const { blocksLocalSongInRoom } = createCommandSource(ref(server))
    expect(blocksLocalSongInRoom(track('netease:1', 'netease'), 'local')).toBe(false)
    expect(blocksLocalSongInRoom(track('local:/a.flac', 'local'), 'remote_sync')).toBe(false)
    // 继续播放当前这首时重新加载，不算切歌
    expect(blocksLocalSongInRoom(server, 'local')).toBe(false)
    mocks.roomId = null
    expect(blocksLocalSongInRoom(track('local:/a.flac', 'local'), 'local')).toBe(false)
    expect(mocks.errors).toEqual([])
  })

  it('knows which songs of a selection a cloud room can take', () => {
    const { songsForRoom } = createCommandSource(ref(null))
    const online = track('netease:1', 'netease')
    const chosen = [server, online, track('local:/a.flac', 'local'), track('qq:1', 'qq')]
    expect(songsForRoom(chosen)).toEqual([online])
    mocks.roomId = null
    expect(songsForRoom(chosen)).toBe(chosen)
    expect(mocks.errors).toEqual([])
  })
})
