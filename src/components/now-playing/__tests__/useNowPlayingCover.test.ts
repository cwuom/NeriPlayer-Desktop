import { effectScope, reactive } from 'vue'
import { expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
  player: { hasPlaybackSession: true, currentTrack: null as { id: string, coverUrl: string } | null },
  peek: vi.fn((url: string) => url),
  resolve: vi.fn<(url: string, options?: { forceRefresh?: boolean }) => Promise<string>>(),
}))

vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))
vi.mock('@/utils/bilibiliCover', () => ({
  normalizeCoverUrlForDisplay: (url: string) => url,
  normalizeProxiedCoverUrl: (url: string) => url,
  peekCoverImage: mocks.peek,
  resolveCoverImage: mocks.resolve,
}))
vi.mock('@/utils/trackCover', () => ({ getTrackCoverUrl: (track: { coverUrl: string } | null) => track?.coverUrl ?? '' }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ info() {}, warn() {}, error() {} }) }))

import { useNowPlayingCover } from '../useNowPlayingCover'

it('does not put the previous song\'s cover back when its retry fails after the song changed', async () => {
  vi.stubGlobal('Image', class { src = '' })
  mocks.player = reactive({ hasPlaybackSession: true, currentTrack: { id: 'a', coverUrl: 'https://cover.test/a' } })
  let fail = (_error: Error) => {}
  mocks.resolve.mockImplementation(() => new Promise((_resolve, reject) => { fail = reject }))
  const scope = effectScope()
  const cover = scope.run(() => useNowPlayingCover())!
  try {
    const image = { getAttribute: () => 'https://cover.test/a', src: 'https://cover.test/a' }
    const retry = cover.handleNowPlayingCoverError({ currentTarget: image } as unknown as Event)
    mocks.player.currentTrack = { id: 'b', coverUrl: 'https://cover.test/b' }
    await vi.waitFor(() => expect(cover.coverUrl.value).toBe('https://cover.test/b'))
    fail(new Error('gone'))
    await retry
    expect(cover.coverUrl.value).toBe('https://cover.test/b')
    expect(cover.coverLoadError.value).toBe(false)
  } finally {
    scope.stop()
    vi.unstubAllGlobals()
  }
})

interface Answer { refresh: boolean, reject: (error: Error) => void, resolve: (url: string) => void }

/** 首次解析还没回来，图片先加载失败触发了刷新 */
async function withPendingRefresh(check: (
  cover: ReturnType<typeof useNowPlayingCover>, first: Answer, refresh: Answer, retry: Promise<void>,
) => Promise<void>) {
  vi.stubGlobal('Image', class { src = '' })
  mocks.player = reactive({ hasPlaybackSession: true, currentTrack: { id: 'a', coverUrl: 'https://cover.test/a' } })
  mocks.peek.mockReturnValue('')
  const answers: Answer[] = []
  mocks.resolve.mockImplementation((_url, options) => new Promise((resolve, reject) => {
    answers.push({ refresh: !!options?.forceRefresh, resolve, reject })
  }))
  const scope = effectScope()
  const cover = scope.run(() => useNowPlayingCover())!
  try {
    const image = { getAttribute: () => 'https://cover.test/a', src: 'https://cover.test/a' }
    const retry = cover.handleNowPlayingCoverError({ currentTarget: image } as unknown as Event)
    expect(answers.map(answer => answer.refresh)).toEqual([false, true])
    await check(cover, answers[0], answers[1], retry)
  } finally {
    scope.stop()
    vi.unstubAllGlobals()
  }
}

it('keeps the refreshed cover when the first request for the same song answers later', () =>
  withPendingRefresh(async (cover, first, refresh, retry) => {
    refresh.resolve('data:image/png;base64,new')
    await retry
    first.reject(new Error('gone'))
    await new Promise(resolve => setTimeout(resolve))
    expect(cover.coverUrl.value).toBe('data:image/png;base64,new')
  }))

it('still shows the cached cover when only the refresh fails', () =>
  withPendingRefresh(async (cover, first, refresh, retry) => {
    refresh.reject(new Error('offline'))
    await retry
    first.resolve('data:image/png;base64,cached')
    await new Promise(resolve => setTimeout(resolve))
    expect(cover.coverUrl.value).toBe('data:image/png;base64,cached')
  }))
