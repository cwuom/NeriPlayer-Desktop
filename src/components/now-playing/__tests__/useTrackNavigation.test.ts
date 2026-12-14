import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, reactive, ref } from 'vue'
import type { YouTubeTrackAlbum } from '@/modules/youtube/youtubeTrackAlbum'
import type { NowPlayingSheetContext } from '../types'

const player = reactive<{ currentTrack: { id: string; artist: string } | null }>({ currentTrack: null })
const push = vi.fn(async () => undefined)
const pending = new Map<string, (album: YouTubeTrackAlbum | null) => void>()

vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: vi.fn() }) }))
vi.mock('vue-router', () => ({ useRouter: () => ({ push }) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ warn: vi.fn(), error: vi.fn() }) }))
vi.mock('@/modules/library/artistTrackNavigation', () => ({
  artistNavigationTargetKey: () => '',
  artistSearchRoute: () => null,
}))
// 每个查询挂起，由测试决定何时、以什么结果返回
vi.mock('@/modules/youtube/youtubeTrackAlbum', () => ({
  youtubeVideoIdOf: (id?: string | null) => (id?.startsWith('youtube:') ? id.slice(8) : null),
  lookupYouTubeTrackAlbum: (videoId: string) =>
    new Promise<YouTubeTrackAlbum | null>((resolve) => pending.set(videoId, resolve)),
}))

const { useTrackNavigation } = await import('../useTrackNavigation')

function setup(source = 'youtube', album = 'Home shelf') {
  const context = {
    ipc: { getNeteaseSongDetail: vi.fn() },
    emit: vi.fn(),
    hideMoreSheet: vi.fn(),
    albumName: ref(album),
    quality: { currentSource: ref(source) },
  } as unknown as NowPlayingSheetContext
  const scope = effectScope()
  const navigation = scope.run(() => useTrackNavigation(context))!
  return { navigation, context, scope }
}

async function settle() {
  await Promise.resolve()
  await nextTick()
}

describe('useTrackNavigation album link', () => {
  beforeEach(() => {
    player.currentTrack = null
    pending.clear()
    push.mockClear()
  })

  it('offers the YouTube Music album only once the lookup finds one', async () => {
    player.currentTrack = { id: 'youtube:v1', artist: 'A' }
    const { navigation, context } = setup()
    expect(navigation.canViewAlbum.value).toBe(false)
    pending.get('v1')!({ browseId: 'MPREb_1', title: 'Real album' })
    await settle()
    expect(navigation.canViewAlbum.value).toBe(true)
    // 曲目自带的专辑名可能是首页货架名，链接提示用查到的专辑名
    expect(navigation.albumLinkName.value).toBe('Real album')
    await navigation.openCurrentAlbum()
    expect(context.emit).toHaveBeenCalledWith('collapse')
    expect(push).toHaveBeenCalledWith({ name: 'youtube-playlist', params: { browseId: 'MPREb_1' } })
  })

  it('music videos without an album keep a plain title', async () => {
    player.currentTrack = { id: 'youtube:mv', artist: 'A' }
    const { navigation } = setup()
    pending.get('mv')!(null)
    await settle()
    expect(navigation.canViewAlbum.value).toBe(false)
  })

  it('a late answer for the previous track is dropped', async () => {
    player.currentTrack = { id: 'youtube:old', artist: 'A' }
    const { navigation } = setup()
    player.currentTrack = { id: 'youtube:new', artist: 'B' }
    await nextTick()
    pending.get('old')!({ browseId: 'MPREb_old', title: 'Old album' })
    await settle()
    expect(navigation.canViewAlbum.value).toBe(false)
    pending.get('new')!({ browseId: 'MPREb_new', title: 'New album' })
    await settle()
    expect(navigation.albumLinkName.value).toBe('New album')
  })

  it('leaving YouTube Music clears the album', async () => {
    player.currentTrack = { id: 'youtube:v1', artist: 'A' }
    const { navigation } = setup()
    pending.get('v1')!({ browseId: 'MPREb_1', title: 'Real album' })
    await settle()
    player.currentTrack = { id: 'bili:BV1', artist: 'C' }
    await nextTick()
    expect(navigation.canViewAlbum.value).toBe(false)
    expect(pending.size).toBe(1)
  })
})
