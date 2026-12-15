import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import { artistNavigationTargetKey, artistSearchRoute } from '@/modules/library/artistTrackNavigation'
import { lookupYouTubeTrackAlbum, youtubeVideoIdOf, type YouTubeTrackAlbum } from '@/modules/youtube/youtubeTrackAlbum'
import { createLogger } from '@/utils/logger'
import { primaryArtistOf } from './nowPlayingHelpers'
import type { NowPlayingSheetContext } from './types'

const log = createLogger('now-playing')

/**
 * 歌名链接与更多面板里的「查看专辑 / 查看歌手」：网易云按歌曲详情取专辑与歌手 ID；
 * YouTube Music 换歌时查一次所属专辑，查到才显示入口（官方 MV 等没有专辑）
 */
export function useTrackNavigation(context: NowPlayingSheetContext) {
  const { ipc, emit, hideMoreSheet, albumName, quality } = context
  const { currentSource } = quality
  const player = usePlayerStore()
  const toast = useToastStore()
  const router = useRouter()
  const { t } = useI18n()

  const currentNeteaseSongNumericId = computed(() => {
    const id = player.currentTrack?.id || ''
    if (!id.startsWith('netease:')) return null
    const num = Number(id.replace('netease:', ''))
    return Number.isFinite(num) && num > 0 ? num : null
  })

  const canViewNeteaseAlbum = computed(() => currentSource.value === 'netease' && !!albumName.value && !!currentNeteaseSongNumericId.value)

  const youtubeAlbum = ref<YouTubeTrackAlbum | null>(null)
  watch(() => player.currentTrack?.id, (trackId) => {
    youtubeAlbum.value = null
    const videoId = youtubeVideoIdOf(trackId)
    if (!videoId) return
    lookupYouTubeTrackAlbum(videoId)
      .then((album) => {
        // 查询期间已经换歌时丢弃，不能把上一首的专辑挂到这一首上
        if (player.currentTrack?.id === trackId) youtubeAlbum.value = album
      })
      .catch((e: unknown) => log.warn('Look up YouTube Music album failed:', e))
  }, { immediate: true })

  const canViewAlbum = computed(() => canViewNeteaseAlbum.value || !!youtubeAlbum.value)
  /**
   * 链接上的提示：YouTube Music 只用查到的专辑名，曲目自带的可能是首页货架名（如 Quick picks），
   * 查到的专辑没有名字时用不带专辑名的通用文案；网易云用曲目自带的专辑名
   */
  const albumLinkLabel = computed(() => {
    const name = youtubeAlbum.value ? youtubeAlbum.value.title : albumName.value
    return name ? t('player.view_album', { name }) : t('player.view_album_untitled')
  })

  const primaryArtistName = computed(() => primaryArtistOf(player.currentTrack?.artist || ''))
  const canViewNeteaseArtist = computed(() =>
    currentSource.value === 'netease' && !!primaryArtistName.value && !!currentNeteaseSongNumericId.value)

  async function openCurrentAlbum() {
    const album = youtubeAlbum.value
    if (album) {
      hideMoreSheet()
      emit('collapse')
      await router.push({ name: 'youtube-playlist', params: { browseId: album.browseId } })
      return
    }
    const songId = currentNeteaseSongNumericId.value
    if (!songId) return
    try {
      const detail = await ipc.getNeteaseSongDetail(songId)
      const song = detail?.songs?.[0]
      const albumId = song?.al?.id || song?.album?.id
      if (!albumId) {
        toast.error(t('player.not_available'))
        return
      }
      hideMoreSheet()
      // 先收起正在播放页，再跳转专辑，避免详情盖在 NP 下面
      emit('collapse')
      await router.push({ name: 'netease-album', params: { id: String(albumId) } })
    } catch (e) {
      log.error('Open album failed:', e)
      toast.error(String(e))
    }
  }

  async function openCurrentArtist() {
    const track = player.currentTrack
    if (!track) return
    const targetKey = artistNavigationTargetKey(track)
    try {
      const searchRoute = artistSearchRoute(track)
      if (searchRoute) {
        hideMoreSheet()
        emit('collapse')
        await router.push(searchRoute)
        return
      }
      const songId = currentNeteaseSongNumericId.value
      if (!songId) return
      const detail = await ipc.getNeteaseSongDetail(songId)
      if (artistNavigationTargetKey(player.currentTrack) !== targetKey) return
      const song = detail?.songs?.[0]
      const artist = (song?.ar || []).find(a => a?.id)
      if (!artist?.id) {
        toast.error(t('player.not_available'))
        return
      }
      hideMoreSheet()
      // 先收起正在播放页，再跳转歌手页，避免详情盖在 NP 下面
      emit('collapse')
      await router.push({
        name: 'netease-artist',
        params: { id: String(artist.id) },
        query: { name: artist.name || primaryArtistName.value },
      })
    } catch (e) {
      if (artistNavigationTargetKey(player.currentTrack) !== targetKey) return
      log.error('Open artist failed:', e)
      toast.error(String(e))
    }
  }

  return {
    canViewAlbum,
    albumLinkLabel,
    primaryArtistName,
    canViewNeteaseArtist,
    openCurrentAlbum,
    openCurrentArtist,
  }
}
