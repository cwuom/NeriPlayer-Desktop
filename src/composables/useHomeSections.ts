// 首页各来源（网易云、B 站、YouTube、本地库）统一成「歌曲列表」和「横向货架」两种栏目，
// 顺序和显示由用户的首页布局决定，页面只管按结果画出来
import { computed, onScopeDispose, ref, type Ref } from 'vue'
import type { RouteLocationRaw } from 'vue-router'
import { useI18n } from 'vue-i18n'
import {
  BILI_MUSIC_HOT_SECTION, BILI_MUSIC_RANK_SECTION, type createBiliMusicHome,
} from '@/modules/bilibili/biliMusicHome'
import { buildHomeBlocks, type HomeSectionShape } from '@/modules/home/homeBlocks'
import { visibleHomeSections } from '@/modules/home/homeLayout'
import { youtubeCollection } from '@/modules/mods/app/collections'
import { biliPlaylistKindOf } from '@/modules/library/biliLibraryPlaylists'
import {
  NETEASE_HOME_SECTIONS, homeSectionMoreRoute, isHomeSectionHidden, type HomeSectionState,
} from '@/modules/library/neteaseHome'
import {
  platformPlaylistFavoriteTarget, type PlatformPlaylistSummary, type PlaylistFavoriteTarget,
} from '@/modules/library/playlistFavorite'
import { continuePlaylistTarget, platformPlaylistTarget } from '@/modules/library/playlistTargets'
import { getPlaybackSourceKind } from '@/modules/playback/playbackSource'
import { buildYoutubeHomeSections, filterYoutubeHomeKinds, type YoutubeHomeCard, type YoutubeHomeSection } from '@/modules/youtube/youtubeHomeLayout'
import { useAuthStore } from '@/stores/auth'
import { useContinuePlaylistsStore } from '@/stores/continuePlaylists'
import { useHistoryStore } from '@/stores/history'
import { useHomeFeedStore } from '@/stores/homeFeed'
import { useLibraryStore } from '@/stores/library'
import { useArrangedHome, type HomeGroup } from '@/stores/mods/app/homeOrder'
import { useModPlacesStore } from '@/stores/mods/places'
import { useRecommendStore } from '@/stores/recommend'
import { useSettingsStore } from '@/stores/settings'
import type { TrackInfo } from '@/types/track'
import { collectionWebUrl, type CollectionMenuTarget } from '@/utils/collectionLinks'

export interface HomeCardItem {
  key: string
  name: string
  coverUrl: string
  meta: string
  round: boolean
  target: CollectionMenuTarget
  favorite: PlaylistFavoriteTarget | null
}

export interface HomeSectionView {
  id: string
  title: string
  note: string
  state: HomeSectionState
  cards: HomeCardItem[]
  /** 点一首只播这一首，不把整组换进队列 */
  single: boolean
  more: RouteLocationRaw | null
  retry: () => void
}

const LOCAL_LIMIT = 24
const PLAYLIST_LIMIT = 12
const DATE_REFRESH_MS = 60_000

type NeteaseDefinition = typeof NETEASE_HOME_SECTIONS[number]
const NETEASE_BY_KEY = new Map<string, NeteaseDefinition>(NETEASE_HOME_SECTIONS.map(section => [section.key, section]))
const songsState = (songs: TrackInfo[]): HomeSectionState => ({ songs, playlists: [], loading: false, error: null })
const hasContent = (state: HomeSectionState) => state.songs.length > 0 || state.playlists.length > 0
/** 没有内容也没有进展的栏目不占位置 */
const isPending = (state: HomeSectionState) => state.loading || Boolean(state.error)

function youtubeCardTarget(card: YoutubeHomeCard): CollectionMenuTarget {
  if (card.cardType !== 'artist') {
    const subject = youtubeCollection(String(card.id), undefined, { title: card.name, coverUrl: card.coverUrl, creator: card.subtitle })
    return { ...platformPlaylistTarget('youtube', card.id), subject }
  }
  return {
    route: { name: 'youtube-artist', params: { browseId: card.id }, query: { name: card.name, cover: card.coverUrl, subtitle: card.subtitle ?? '' } },
    webUrl: collectionWebUrl('youtube', 'artist', card.id),
    subject: { platform: 'youtube', kind: 'artist', id: String(card.id), title: card.name, coverUrl: card.coverUrl },
  }
}

/** 应用常驻不关，每日推荐上的日期要跟着跨天走 */
function useToday(locale: Ref<string>) {
  const now = ref(new Date())
  const timer = setInterval(() => { now.value = new Date() }, DATE_REFRESH_MS)
  onScopeDispose(() => clearInterval(timer))
  return computed(() => new Intl.DateTimeFormat(locale.value, { month: 'long', day: 'numeric', weekday: 'short' }).format(now.value))
}

export function useHomeSections(biliMusic: ReturnType<typeof createBiliMusicHome>) {
  const settings = useSettingsStore()
  const auth = useAuthStore()
  const feed = useHomeFeedStore()
  const recommend = useRecommendStore()
  const history = useHistoryStore()
  const library = useLibraryStore()
  const recentPlaylists = useContinuePlaylistsStore()
  const modPlaces = useModPlacesStore()
  const { t, locale } = useI18n()
  const today = useToday(locale)
  const international = computed(() => settings.internationalizationEnabled)

  function view(id: string, title: string, state: HomeSectionState, extra: Partial<HomeSectionView> = {}): HomeSectionView {
    return { id, title, note: '', state, cards: [], single: false, more: null, retry: () => {}, ...extra }
  }

  const trackCountText = (count?: number) => count ? t('player.track_count', { count }) : ''

  function playlistCard(platform: string, playlist: PlatformPlaylistSummary): HomeCardItem {
    return {
      key: `${platform}:${playlist.id}`,
      name: playlist.name,
      coverUrl: playlist.coverUrl ?? '',
      meta: trackCountText(playlist.trackCount),
      round: false,
      target: platformPlaylistTarget(platform, playlist.id),
      favorite: platformPlaylistFavoriteTarget(platform, playlist),
    }
  }

  /** 只有歌单能收藏，专辑和歌手卡片的菜单不带收藏 */
  function youtubeCard(card: YoutubeHomeCard): HomeCardItem {
    return {
      ...playlistCard('youtube', card),
      meta: card.subtitle ?? '',
      round: card.cardType === 'artist',
      target: youtubeCardTarget(card),
      favorite: card.cardType ? null : platformPlaylistFavoriteTarget('youtube', card),
    }
  }

  function neteaseView(definition: NeteaseDefinition): HomeSectionView | null {
    const state = feed.sections[definition.key]
    const allowed = !definition.requiresLogin || auth.netease.loggedIn
    if (!allowed || isHomeSectionHidden(state) || !(hasContent(state) || isPending(state))) return null
    return view(definition.key, t(definition.titleKey), state, {
      note: definition.key === 'daily_recommend' ? today.value : '',
      cards: state.playlists.map(playlist => playlistCard('netease', playlist)),
      more: homeSectionMoreRoute(definition.key),
      retry: () => void feed.retry(definition.key),
    })
  }

  const youtubeSections = computed(() => international.value ? buildYoutubeHomeSections(recommend.homeFeedShelves) : [])
  const spotlight = new Set(['youtube_guess', 'youtube_daily'])
  const youtubeFeed = computed(() => filterYoutubeHomeKinds(
    youtubeSections.value.filter(section => !spotlight.has(section.key)),
    visibleHomeSections(settings.homeLayout, 'feed'),
  ))

  function youtubeView(section: YoutubeHomeSection): HomeSectionView {
    return view(section.key, section.titleKey ? t(section.titleKey) : section.title,
      { songs: section.songs, playlists: section.playlists, loading: false, error: null },
      { cards: section.playlists.map(youtubeCard) })
  }

  const recentTracks = computed(() => history.entries
    .filter(entry => international.value || getPlaybackSourceKind(entry.track) !== 'youtube')
    .slice(0, LOCAL_LIMIT).map(entry => entry.track))

  // 首页只放自建收藏夹；订阅的收藏夹和合集在音乐库里看，合集打开还要带 UP 主 mid
  const biliFavorites = computed(() => (recommend.userPlaylists.bilibili ?? [])
    .filter(playlist => biliPlaylistKindOf(playlist) === 'CREATED_FAVORITE').slice(0, PLAYLIST_LIMIT)
    .map(playlist => playlistCard('bilibili', { ...playlist, kind: biliPlaylistKindOf(playlist) })))

  const myPlaylists = computed(() => Object.entries(recommend.userPlaylists)
    .filter(([platform]) => platform !== 'bilibili' && (platform !== 'youtube' || international.value))
    .flatMap(([platform, playlists]) => playlists.map(playlist => playlistCard(platform, playlist)))
    .slice(0, PLAYLIST_LIMIT))

  const continueCards = computed(() => recentPlaylists.playlists.flatMap((playlist): HomeCardItem[] => {
    const opened = continuePlaylistTarget(playlist)
    return opened ? [{
      key: playlist.key, name: playlist.name, coverUrl: playlist.coverUrl, meta: trackCountText(playlist.trackCount),
      round: playlist.source.toLowerCase() === 'localartist', ...opened,
    }] : []
  }))

  function shelfView(id: string, title: string, cards: HomeCardItem[], more: RouteLocationRaw | null): HomeSectionView | null {
    return cards.length ? view(id, title, songsState([]), { cards, more }) : null
  }

  function tracksView(id: string, title: string, songs: TrackInfo[], more: RouteLocationRaw): HomeSectionView | null {
    return songs.length ? view(id, title, songsState(songs), { single: true, more }) : null
  }

  const ownSections: Record<string, () => HomeSectionView | null> = {
    // 榜单一直显示，切到空榜时还能切回来
    bili_music_rank: () => view('bili_music_rank', t(BILI_MUSIC_RANK_SECTION.titleKey), biliMusic.state.rank, { retry: () => void biliMusic.loadRank(true) }),
    bili_music_hot: () => hasContent(biliMusic.state.hot) || isPending(biliMusic.state.hot)
      ? view('bili_music_hot', t(BILI_MUSIC_HOT_SECTION.titleKey), biliMusic.state.hot, { retry: () => void biliMusic.loadHot(true) })
      : null,
    continue: () => shelfView('continue', t('home.continue_play'), continueCards.value, null),
    recent: () => tracksView('recent', t('home.recent_play'), recentTracks.value, '/recent'),
    local_music: () => tracksView('local_music', t('home.local_music'), library.tracks.slice(0, LOCAL_LIMIT), '/library'),
    bili_favorites: () => international.value ? null
      : shelfView('bili_favorites', t('library.bilibili_favorites'), biliFavorites.value, { name: 'library', query: { tab: 'bilibili_favorites' } }),
    my_playlists: () => shelfView('my_playlists', t('home.my_playlists'), myPlaylists.value, '/library'),
  }

  function resolveView(id: string): HomeSectionView | null {
    const definition = NETEASE_BY_KEY.get(id)
    if (definition) return neteaseView(definition)
    const youtube = [...youtubeSections.value.filter(section => spotlight.has(section.key)), ...youtubeFeed.value]
      .find(section => section.key === id)
    return youtube ? youtubeView(youtube) : ownSections[id]?.() ?? null
  }

  /** 交给模组整理的只有平台的推荐，分组的名字和手机上一样 */
  function groupOf({ id, title, state, cards }: HomeSectionView): HomeGroup<HomeCardItem> {
    const [source, section] = NETEASE_BY_KEY.has(id) ? ['netease' as const, id]
      : id.startsWith('bili_music_') ? ['bilibili' as const, id.slice('bili_'.length)]
        : ownSections[id] ? ['' as const, ''] : ['youtube' as const, title]
    return { id, source, section, songs: state.songs, cards }
  }

  const plainViews = computed(() => {
    const ids = [...NETEASE_BY_KEY.keys(), ...Object.keys(ownSections), ...youtubeSections.value.map(section => section.key)]
    return new Map(ids.flatMap((id) => {
      const section = resolveView(id)
      return section ? [[id, section] as const] : []
    }))
  })
  const arranged = useArrangedHome(() => [...plainViews.value.values()].map(groupOf))

  /** 模组把一组全拿掉时，连标题一起不显示。榜单要留着，才能切到别的榜 */
  function arrangedView(view: HomeSectionView): HomeSectionView | null {
    const group = groupOf(view)
    const shown = arranged.value(group)
    if (shown === group) return view
    if (view.id !== BILI_MUSIC_RANK_SECTION.key && !shown.songs.length && !shown.cards.length) return null
    return { ...view, state: { ...view.state, songs: [...shown.songs] }, cards: [...shown.cards] }
  }
  const views = computed(() => new Map([...plainViews.value].flatMap(([id, view]) => {
    const shown = arrangedView(view)
    return shown ? [[id, shown] as const] : []
  })))

  /** 哪些栏目画成歌曲列表：歌单类的栏目加载时还没有卡片，不能靠内容判断 */
  function shapeOf(id: string): HomeSectionShape {
    // 漫游跟着网易云账号走，未登录时不显示（对齐 Android）
    if (id === 'private_fm') return auth.netease.loggedIn ? 'feature' : null
    const section = views.value.get(id)
    if (!section) return null
    if (id === 'daily_recommend') return 'feature'
    const kind = NETEASE_BY_KEY.get(id)?.kind
    if (kind) return kind === 'songs' ? 'songs' : 'shelf'
    return section.cards.length ? 'shelf' : 'songs'
  }

  const blocks = computed(() => buildHomeBlocks(
    settings.homeLayout,
    international.value ? 'international' : 'domestic',
    shapeOf,
    major => major === 'feed' ? youtubeFeed.value.map(section => section.key) : null,
    modPlaces.arrange,
  ))

  return { blocks, views, youtubeSections }
}
