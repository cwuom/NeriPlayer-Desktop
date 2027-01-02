<script setup lang="ts">
import { ref, shallowRef, computed, watch, onMounted, onBeforeUnmount } from 'vue'
import { useRoute, useRouter, type RouteLocationRaw } from 'vue-router'

defineOptions({ name: 'ExploreView' })
import { useI18n } from 'vue-i18n'
import { readText } from '@tauri-apps/plugin-clipboard-manager'
import {
  exploreKindsFor, useExploreSearchStore,
  type ExploreCollection, type ExploreItem, type ExploreKind, type ExploreSong,
} from '@/stores/exploreSearch'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { useAuthStore } from '@/stores/auth'
import { useRecommendStore, type HomeFeedItem, type PlaylistInfo } from '@/stores/recommend'
import { useSettingsStore } from '@/stores/settings'
import { useSearchHistoryStore } from '@/stores/searchHistory'
import { useBiliVideoPartsStore } from '@/stores/biliVideoParts'
import { useServerStore } from '@/stores/server'
import ServerExplorePane from '@/components/server/ServerExplorePane.vue'
import { SERVER_SEARCH_KINDS } from '@/modules/server/types'
import ModIconView from '@/components/mods/ModIconView.vue'
import ModBarButtons from '@/components/mods/places/ModBarButtons.vue'
import ModPlaceCards from '@/components/mods/places/ModPlaceCards.vue'
import ModExplorePane from '@/components/mods/source/ModExplorePane.vue'
import ModLinkResult from '@/components/mods/source/ModLinkResult.vue'
import type { ModIcon } from '@/modules/mods/types'
import { modLinkIn } from '@/stores/mods/catalog'
import { exploreTabs, findTab, type ModTabKey } from '@/stores/mods/sources'
import { useModsStore } from '@/stores/mods'
import { invoke } from '@tauri-apps/api/core'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import TrackContextMenu from '@/components/TrackContextMenu.vue'
import CollectionContextMenu from '@/components/CollectionContextMenu.vue'
import { biliNumber, youtubeCollection } from '@/modules/mods/app/collections'
import { platformPlaylistFavoriteTarget } from '@/modules/library/playlistFavorite'
import { collectionWebUrl, type CollectionMenuTarget, type MenuCollection } from '@/utils/collectionLinks'
import { formatTrackDuration as formatDuration } from '@/utils/timeFormat'
import { biliCreatorStats } from '@/modules/search/creatorMeta'
import { homeSectionFailureText, neteaseFailureText } from '@/modules/search/neteaseFailure'
import { homeFeedItemToTrack, youtubeHomeItemKind } from '@/modules/youtube/youtubeHomeLayout'
import { biliPlaylistRoute } from '@/modules/library/biliPlaylistReference'
import { biliPlaylistWebUrl } from '@/components/library/favoriteLinks'
import { isImeKey } from '@/modules/shortcuts/imeKey'

const router = useRouter()
const route = useRoute()
const { t, locale } = useI18n()
const searchStore = useExploreSearchStore()
const player = usePlayerStore()
const auth = useAuthStore()
const recommend = useRecommendStore()
const settings = useSettingsStore()
const searchHistory = useSearchHistoryStore()
const biliParts = useBiliVideoPartsStore()

// 搜索
const searchQuery = ref('')
const isFocused = ref(false)

// 平台 Tab
// 探索页不含 QQ 音乐（QQ 的搜索/播放/账号能力仍保留在其它模块）
// 「链接」页对齐 Android LINK_RECOGNITION：粘贴分享链接直接识别出歌曲、歌单或歌手
// 「音乐服务器」页有自己的分类、分页和错误处理，整块交给 ServerExplorePane
// 每个模组音源、模组放在这里的页面各占一页，由 ModExplorePane 负责
type SearchPlatform = 'netease' | 'bilibili' | 'youtube'
type PlatformTab = SearchPlatform | 'server' | 'link' | ModTabKey
const PLATFORM_KEYS: PlatformTab[] = ['netease', 'bilibili', 'youtube', 'server', 'link']
const servers = useServerStore()
void servers.ensureLoaded()
// 国际化开启时 YouTube Music 为高优先级来源: tab 提前且作为默认平台
const ytmFirst = settings.internationalizationEnabled
const defaultPlatform: SearchPlatform = ytmFirst ? 'youtube' : 'netease'
const initialPlatform = PLATFORM_KEYS.find(key => key === route.query.platform) ?? defaultPlatform
const activeTab = ref<PlatformTab>(initialPlatform)
/** 正在搜的内置平台，其余的标签各有各的搜索 */
const searchPlatform = computed<SearchPlatform | null>(() =>
  (['netease', 'bilibili', 'youtube'] as const).find(key => key === activeTab.value) ?? null)

const mods = useModsStore()
const modTabs = computed(exploreTabs)
const modTab = computed(() => modTabs.value.find(tab => tab.key === activeTab.value) ?? null)
/** 从歌手名这些地方跳过来时，指定要看标签里的哪个来源、哪一类 */
const modFocus = shallowRef<{ entryId: string | null, kind: string | null } | null>(null)
/** 贴进来的是模组平台的链接时，不管在哪个标签都直接认出来 */
const modLink = computed(() => modLinkIn(searchQuery.value))

const platformTabs = computed(() => {
  const tabs: Array<{ key: PlatformTab; label: string; icon?: string; symbol?: string; modIcon?: ModIcon }> = [
    { key: 'netease', label: t('settings.netease_account'), icon: '/icons/ic_netease.svg' },
    { key: 'bilibili', label: t('settings.bilibili_account'), icon: '/icons/ic_bilibili.svg' },
    { key: 'youtube', label: t('settings.youtube_account'), icon: '/icons/ic_youtube.svg' },
  ]
  if (settings.internationalizationEnabled) {
    tabs.unshift(...tabs.splice(2, 1))
  }
  if (servers.hasServers) tabs.push({ key: 'server', label: t('server.title'), symbol: 'dns' })
  for (const { key, title, icon } of modTabs.value) tabs.push({ key, label: title, symbol: 'extension', modIcon: icon ?? undefined })
  tabs.push({ key: 'link', label: t('explore.tab_link'), symbol: 'link' })
  return tabs
})

// 每个平台记住自己上次选的分类，切回来不用重选
const searchKinds = ref<Record<SearchPlatform, ExploreKind>>({ netease: 'songs', bilibili: 'songs', youtube: 'songs' })
const activeKind = computed<ExploreKind>(() => searchPlatform.value ? searchKinds.value[searchPlatform.value] : 'songs')
const kindOptions = computed(() => searchPlatform.value ? exploreKindsFor(searchPlatform.value, settings.youtubeHideMusicVideos) : [])
const KIND_ICONS: Record<ExploreKind, string> = {
  songs: 'music_note', playlists: 'queue_music', artists: 'person', videos: 'smart_display', creators: 'account_circle',
  albums: 'album', featured_playlists: 'queue_music', community_playlists: 'queue_music',
}
function selectKind(kind: ExploreKind) {
  if (!searchPlatform.value || searchKinds.value[searchPlatform.value] === kind) return
  searchKinds.value = { ...searchKinds.value, [searchPlatform.value]: kind }
}
const searchPlaceholder = computed(() => activeTab.value === 'link' ? t('explore.link_placeholder') : t('explore.search_placeholder'))

// 网易云歌单 Tag
const TAG_KEYS = [
  'tag_all', 'tag_pop', 'tag_soundtrack', 'tag_chinese', 'tag_nostalgia', 'tag_rock',
  'tag_acg', 'tag_western', 'tag_fresh', 'tag_night', 'tag_children', 'tag_folk',
  'tag_japanese', 'tag_romantic', 'tag_study', 'tag_korean', 'tag_work', 'tag_electronic',
  'tag_cantonese', 'tag_dance', 'tag_sad', 'tag_game', 'tag_afternoon_tea', 'tag_healing',
  'tag_rap', 'tag_light_music',
] as const

// Tag key -> 网易云 API 的 cat 参数值
const TAG_TO_CAT: Record<string, string> = {
  tag_all: '全部', tag_pop: '流行', tag_soundtrack: '影视原声', tag_chinese: '华语',
  tag_nostalgia: '怀旧', tag_rock: '摇滚', tag_acg: 'ACG', tag_western: '欧美',
  tag_fresh: '清新', tag_night: '夜晚', tag_children: '儿童', tag_folk: '民谣',
  tag_japanese: '日语', tag_romantic: '浪漫', tag_study: '学习', tag_korean: '韩语',
  tag_work: '工作', tag_electronic: '电子', tag_cantonese: '粤语', tag_dance: '舞曲',
  tag_sad: '伤感', tag_game: '游戏', tag_afternoon_tea: '下午茶', tag_healing: '治愈',
  tag_rap: '说唱', tag_light_music: '轻音乐',
}

const DEFAULT_TAG_COUNT = 26  // 桌面端屏幕足够大，默认显示全部
const tagsExpanded = ref(true)
const selectedTag = ref('tag_all')
const visibleTags = computed(() =>
  tagsExpanded.value ? TAG_KEYS : TAG_KEYS.slice(0, DEFAULT_TAG_COUNT)
)

// 精品歌单（按 Tag）
const qualityPlaylists = ref<PlaylistInfo[]>([])
const isLoadingPlaylists = ref(false)

interface SearchResult {
  id: string
  title: string
  artist: string
  album: string
  duration_ms: number
  source: string
  cover_url: string | null
}

interface DiscoveryShelf {
  key: string
  /** i18n key 前缀，渲染时取 `${labelKey}_title` / `${labelKey}_subtitle`，跟随语言切换 */
  labelKey: string
  platform: PlatformTab
  items: SearchResult[]
}

const biliDiscoveryShelves = ref<DiscoveryShelf[]>([])
const youtubeDiscoveryShelves = ref<DiscoveryShelf[]>([])
const isLoadingBiliDiscovery = ref(false)
const isLoadingYoutubeDiscovery = ref(false)

/** 默认内容取完了还是空的平台，带着没取到的原因（只是没有内容时为 null） */
const emptyPlatforms = shallowRef<Partial<Record<SearchPlatform, { error: unknown }>>>({})
function markEmpty(platform: SearchPlatform, empty: { error: unknown } | undefined) {
  emptyPlatforms.value = { ...emptyPlatforms.value, [platform]: empty }
}

// query 是平台侧的搜索词，不随界面语言变化
const biliDiscoveryQueries = [
  { key: 'bili-hot', labelKey: 'explore.bili_shelf_live', query: '音乐现场' },
  { key: 'bili-vocal', labelKey: 'explore.bili_shelf_cover', query: '翻唱 音乐' },
  { key: 'bili-acg', labelKey: 'explore.bili_shelf_acg', query: 'ACG 音乐' },
]

const youtubeDiscoveryQueries = [
  { key: 'yt-new', labelKey: 'explore.yt_shelf_new', query: 'new music mix' },
  { key: 'yt-live', labelKey: 'explore.yt_shelf_live', query: 'live session music' },
  { key: 'yt-focus', labelKey: 'explore.yt_shelf_focus', query: 'focus chill music' },
]

// 每次作废都换一个请求号：按旧内容偏好发出的关键词货架晚到时不能再填回来
const discoveryRequestIds = { bilibili: 0, youtube: 0 }

function resetYoutubeDiscoveryShelves() {
  discoveryRequestIds.youtube++
  youtubeDiscoveryShelves.value = []
  isLoadingYoutubeDiscovery.value = false
  markEmpty('youtube', undefined)
}

async function loadDiscoveryShelves(platform: 'bilibili' | 'youtube') {
  const queries = platform === 'bilibili' ? biliDiscoveryQueries : youtubeDiscoveryQueries
  const loading = platform === 'bilibili' ? isLoadingBiliDiscovery : isLoadingYoutubeDiscovery
  const target = platform === 'bilibili' ? biliDiscoveryShelves : youtubeDiscoveryShelves
  if (target.value.length > 0 || loading.value) return

  const requestId = ++discoveryRequestIds[platform]
  loading.value = true
  markEmpty(platform, undefined)
  let failure: unknown = null
  try {
    const results = await Promise.all(queries.map(async q => {
      try {
        const items = await invoke<SearchResult[]>('search', { query: q.query, platform })
        return { key: q.key, labelKey: q.labelKey, platform, items: items.slice(0, 10) }
      } catch (error) {
        failure ??= error
        return { key: q.key, labelKey: q.labelKey, platform, items: [] }
      }
    }))
    if (requestId === discoveryRequestIds[platform]) target.value = results.filter(shelf => shelf.items.length > 0)
  } finally {
    if (requestId === discoveryRequestIds[platform]) {
      loading.value = false
      if (!target.value.length) markEmpty(platform, { error: failure })
    }
  }
}

const youtubeFeedShelves = computed(() => recommend.homeFeedShelves.filter(shelf => shelf.items.length > 0).slice(0, 4))

/// 游客和登录用户都先看 YouTube Music 首页信息流的前几个货架，取不到才退回关键词货架。
/// Android getExplorePlaylists 登录时先给资料库歌单、游客只取首页歌单卡，这里仍沿用桌面端的货架展示
async function loadYoutubeDiscovery() {
  if (!auth.statusChecked) return
  markEmpty('youtube', undefined)
  await recommend.ensureHomeFeed(auth.youtube.loggedIn)
  if (activeTab.value === 'youtube' && youtubeFeedShelves.value.length === 0) void loadDiscoveryShelves('youtube')
}

// 登录态是启动后异步拉回来的：查完或登录状态变了再按当前身份拉，
// 否则挂载时正停在 YouTube tab 就会一直空着或停在旧身份的内容上
watch(
  [() => auth.statusChecked, () => auth.youtube.loggedIn],
  () => {
    if (activeTab.value === 'youtube') void loadYoutubeDiscovery()
  },
)

// 连续点标签时只采纳最后一次请求，避免慢响应把旧标签的歌单盖回来
let tagRequestSeq = 0
async function loadQualityByTag(tagKey: string) {
  const requestId = ++tagRequestSeq
  selectedTag.value = tagKey
  isLoadingPlaylists.value = true
  markEmpty('netease', undefined)
  const cat = TAG_TO_CAT[tagKey] || '全部'
  let failure: unknown = null
  const playlists = await recommend.fetchHighQualityPlaylists(cat, 30).catch((error: unknown): PlaylistInfo[] => {
    failure = error
    return []
  })
  if (requestId !== tagRequestSeq) return
  qualityPlaylists.value = playlists
  markEmpty('netease', playlists.length ? undefined : { error: failure })
  isLoadingPlaylists.value = false
}

// 搜索逻辑
const isSearching = computed(() => !!searchQuery.value.trim())

let searchTimer: ReturnType<typeof setTimeout> | null = null
function runSearch() {
  const platform = modLink.value ? null : searchPlatform.value ?? (activeTab.value === 'link' ? 'link' : null)
  if (platform) void searchStore.search(platform, activeKind.value, searchQuery.value)
}
watch(searchQuery, (q) => {
  if (searchTimer) clearTimeout(searchTimer)
  if (!q.trim()) {
    searchStore.clear()
    // 回到发现状态：搜索期间内容偏好变过的话关键词货架已作废，这里按新偏好补载
    if (activeTab.value === 'youtube') void loadYoutubeDiscovery()
    return
  }
  // 粘贴链接不需要等用户停手
  searchTimer = setTimeout(runSearch, activeTab.value === 'link' ? 0 : 300)
})
watch(activeKind, () => {
  if (searchQuery.value.trim()) runSearch()
})

// 内容偏好已交给后端：隐藏 MV 时从视频分类退回歌曲，正在看的 YouTube 搜索或发现页按新目录重取（对齐 Android updateYouTubeBrowseContext）
watch(() => recommend.youtubeCatalogRevision, () => {
  const kindHidden = !exploreKindsFor('youtube', settings.youtubeHideMusicVideos).includes(searchKinds.value.youtube)
  if (kindHidden) searchKinds.value = { ...searchKinds.value, youtube: 'songs' }
  // 关键词货架没有内容标签，前端没法按新偏好过滤：换目录就整组作废，下次按新偏好重取
  resetYoutubeDiscoveryShelves()
  if (activeTab.value !== 'youtube') return
  if (!searchQuery.value.trim()) void loadYoutubeDiscovery()
  // 分类变了时由 activeKind 的监听重搜
  else if (!kindHidden) runSearch()
})

// 页面被 KeepAlive 缓存：离开探索页时 route.query 属于别的页面，不能据此清空搜索
watch(() => route.query.q, (q) => {
  if (route.name !== 'explore') return
  const value = typeof q === 'string' ? q.trim() : ''
  if (searchQuery.value !== value) searchQuery.value = value
}, { immediate: true })

function retrySearch() {
  if (searchQuery.value.trim()) runSearch()
}

// 网易云风控、限流不能显示成通用的“检查网络”，要告诉用户该换网络还是稍后再试
const searchFailureText = computed(() => {
  const failure = neteaseFailureText(searchStore.error)
  return failure ? t(failure.key, failure.params) : t('explore.search_failed')
})

/** 默认内容是空的时候要说的话；还在取、已经有内容时为 null */
const emptyNotice = computed(() => {
  const empty = searchPlatform.value && emptyPlatforms.value[searchPlatform.value]
  // 首页那边后来取到了信息流，这里也跟着有内容
  if (!empty || (searchPlatform.value === 'youtube' && youtubeFeedShelves.value.length > 0)) return null
  if (empty.error === null) return { icon: 'search_off', text: t('player.no_results') }
  const { key, params } = homeSectionFailureText(empty.error)
  return { icon: 'wifi_off', text: t(key, params ?? {}) }
})

function reloadDefaultContent() {
  if (activeTab.value === 'netease') void loadQualityByTag(selectedTag.value)
  else if (activeTab.value === 'bilibili') void loadDiscoveryShelves('bilibili')
  else if (activeTab.value === 'youtube') void loadYoutubeDiscovery()
}

async function pasteLink() {
  try {
    const text = (await readText())?.trim()
    if (text) searchQuery.value = text
  } catch {
    // 剪贴板里不是文本时什么都不做
  }
}

// 列表滚到底自动加载下一页（网易云、B 站按页码，YouTube 按游标）
const loadMoreSentinel = ref<HTMLElement | null>(null)
let loadMoreObserver: IntersectionObserver | null = null
watch(loadMoreSentinel, (element) => {
  loadMoreObserver?.disconnect()
  if (!element) return
  loadMoreObserver = new IntersectionObserver((entries) => {
    if (entries.some(entry => entry.isIntersecting) && searchPlatform.value) {
      void searchStore.loadMore(searchPlatform.value, activeKind.value, searchQuery.value)
    }
  }, { rootMargin: '400px 0px' })
  loadMoreObserver.observe(element)
})
onBeforeUnmount(() => loadMoreObserver?.disconnect())

const songResults = computed(() => searchStore.items.filter((item): item is ExploreSong => item.kind === 'song'))

function songToTrack(song: ExploreSong): TrackInfo {
  return {
    id: song.id,
    title: song.title,
    artist: song.artist,
    album: song.album || '',
    durationMs: song.duration_ms,
    coverUrl: song.cover_url || '',
    audioUrl: '',
  } as TrackInfo
}

// 搜索只播放选中的版本，避免其余翻唱结果自动进入队列
function openResult(item: ExploreItem) {
  if (item.kind === 'song') {
    rememberSearch()
    const track = songToTrack(item)
    void biliParts.request(track, () => player.playAll([track], track.id))
    return
  }
  if (item.kind === 'notice') return
  rememberSearch()
  openCollection(item)
}

/** 合集元数据缺名称时按 id 起名（对齐 Android explore_link_bili_playlist_fallback）：详情页没有名称就不能收藏 */
function collectionName(item: ExploreCollection): string {
  if (item.name || item.platform !== 'bilibili' || !item.collection_mid) return item.name
  return t('explore.link_bili_playlist_fallback', { id: item.id })
}

function collectionRoute(item: ExploreCollection): RouteLocationRaw {
  if (item.kind === 'playlist') {
    if (item.platform === 'netease') return { name: 'netease-playlist', params: { id: item.id } }
    // 合集分享链接解析出的是 UP 主合集，要带 mid 按空间归档分页，不能当收藏夹打开
    if (item.platform === 'bilibili' && item.collection_mid) {
      return biliPlaylistRoute({
        id: item.id, kind: 'COLLECTION', mid: String(item.collection_mid), name: collectionName(item),
        coverUrl: item.cover_url ?? '', trackCount: item.track_count, uploader: item.subtitle,
      }) ?? { name: 'explore' }
    }
    if (item.platform === 'bilibili') return { name: 'bili-playlist', params: { mediaId: item.id } }
    return { name: 'youtube-playlist', params: { browseId: item.id } }
  }
  const query = { name: item.name, cover: item.cover_url || '' }
  if (item.platform === 'netease') return { name: 'netease-artist', params: { id: item.id }, query }
  if (item.platform === 'bilibili') return { name: 'bili-artist', params: { mid: item.id }, query }
  return { name: 'youtube-artist', params: { browseId: item.id }, query: { ...query, subtitle: item.subtitle } }
}

function openCollection(item: ExploreCollection) {
  void router.push(collectionRoute(item))
}

function collectionMeta(item: ExploreCollection): string {
  if (item.kind === 'playlist') {
    const count = item.track_count ? t('library.track_count', { count: item.track_count }) : ''
    return [count, item.subtitle].filter(Boolean).join(' · ')
  }
  // 网易云歌手副标题是「单曲数|专辑数」
  const [songs, albums] = item.subtitle.split('|')
  if (item.platform === 'netease' && albums !== undefined) {
    return t('explore.artist_meta', { songs: Number(songs) || 0, albums: Number(albums) || 0 })
  }
  if (item.platform === 'bilibili') {
    const stats = biliCreatorStats(item, locale.value)
    if (stats) return t('explore.bili_creator_meta', stats)
    return item.subtitle || t('explore.bili_creator_uid', { mid: item.id })
  }
  return item.subtitle
}

function resultKey(item: ExploreItem, index: number): string {
  if (item.kind === 'song') return `song:${item.id}`
  if (item.kind === 'notice') return `notice:${index}`
  return `${item.kind}:${item.platform}:${item.id}`
}

// 边输入边搜，只在确认时（回车、播放结果、点历史）记历史，免得记下半截关键词
function rememberSearch() {
  if (activeTab.value === 'link') return
  searchHistory.record(searchQuery.value)
}

function searchFromHistory(keyword: string) {
  searchQuery.value = keyword
  searchHistory.record(keyword)
}


watch(() => route.query.platform, (platform) => {
  if (route.name !== 'explore') return
  const known = PLATFORM_KEYS.find(key => key === platform)
  if (known) activeTab.value = known
})

// 跳到模组的标签：刚打开应用时模组可能还没读好，等它出现
watch([() => route.query.platform, () => route.query.kind, modTabs], ([platform, kind, tabs], old) => {
  if (route.name !== 'explore' || typeof platform !== 'string' || !platform.startsWith('mod:')) return
  const arrived = platform !== old[0] || kind !== old[1] || !findTab(old[2] ?? [], platform)
  const found = arrived ? findTab(tabs, platform) : null
  if (!found) return
  activeTab.value = found.tab.key
  modFocus.value = { entryId: found.entryId, kind: typeof kind === 'string' ? kind : null }
}, { immediate: true })

// 正在看的模组停用或卸载了，退回默认平台。只是重新启动的很快就会回来，等一下
let modGone: ReturnType<typeof setTimeout> | undefined
watch(() => mods.ready && activeTab.value.startsWith('mod:') && !modTab.value, (gone) => {
  clearTimeout(modGone)
  if (gone) modGone = setTimeout(() => { activeTab.value = defaultPlatform }, 2_000)
})
onBeforeUnmount(() => clearTimeout(modGone))

// 最后一台服务器移除后标签随之消失，退回默认平台
watch(() => servers.loaded && !servers.hasServers, (none) => {
  if (none && activeTab.value === 'server') activeTab.value = defaultPlatform
}, { immediate: true })

// 播放页「找不到这位创作者」时带 kind=creators/artists 跳来，直接落在对应分类
watch(() => [route.query.platform, route.query.kind], ([, kind]) => {
  if (route.name !== 'explore' || typeof kind !== 'string' || activeTab.value === 'link') return
  if (activeTab.value === 'server') {
    servers.exploreKind = SERVER_SEARCH_KINDS.find(item => item === kind) ?? servers.exploreKind
    // 按名字找歌手时不受上次选的服务器限制，否则可能搜不到
    servers.exploreProfileId = null
    return
  }
  if (kindOptions.value.includes(kind as ExploreKind)) selectKind(kind as ExploreKind)
}, { immediate: true })

// 切换平台 Tab 时，如果有搜索关键词则重新搜索
watch(activeTab, (tab) => {
  if (tab === 'server' || tab.startsWith('mod:')) {
    searchStore.clear()
    return
  }
  if (searchQuery.value.trim()) {
    runSearch()
    return
  }
  if (tab === 'bilibili') void loadDiscoveryShelves('bilibili')
  if (tab === 'youtube') void loadYoutubeDiscovery()
})

// 工具函数
function discoveryTrack(r: SearchResult): TrackInfo {
  return {
    id: r.id,
    title: r.title,
    artist: r.artist,
    album: r.album || '',
    durationMs: r.duration_ms,
    coverUrl: r.cover_url || '',
    audioUrl: '',
  }
}

function playResult(r: SearchResult) {
  rememberSearch()
  const track = discoveryTrack(r)
  void biliParts.request(track, () => player.play(track))
}

const trackMenuRef = ref<InstanceType<typeof TrackContextMenu> | null>(null)

const collectionMenuRef = ref<InstanceType<typeof CollectionContextMenu> | null>(null)

/** 交给模组的样子。YouTube 的专辑和歌单搜出来是同一类，按编号认 */
function exploreCollection({ platform, kind, id, name, cover_url, subtitle, track_count, collection_mid }: ExploreCollection): MenuCollection {
  const about = { title: name, coverUrl: cover_url, songCount: track_count, ...(kind === 'playlist' ? { creator: subtitle } : {}) }
  if (platform === 'youtube' && kind === 'playlist') return youtubeCollection(id, undefined, about)
  return { platform, kind, id: collection_mid ? biliNumber('COLLECTION', id) : id, ...about }
}

function openResultMenu(event: MouseEvent, item: ExploreItem) {
  if (item.kind === 'song') trackMenuRef.value?.open(event, songToTrack(item))
  else if (item.kind !== 'notice') {
    collectionMenuRef.value?.open(event, {
      route: collectionRoute(item),
      webUrl: item.platform === 'bilibili' && item.collection_mid
        ? biliPlaylistWebUrl('COLLECTION', item.id, String(item.collection_mid))
        : collectionWebUrl(item.platform, item.kind, item.id),
      subject: exploreCollection(item),
    })
  }
}

// 菜单播放沿用对应入口的队列和搜索历史行为
function playFromMenu(track: TrackInfo) {
  const song = songResults.value.find(item => item.id === track.id)
  if (song) openResult(song)
  else void biliParts.request(track, () => player.play(track))
}

function goToPlaylist(pl: PlaylistInfo) {
  void router.push({ name: 'netease-playlist', params: { id: pl.id } })
}

function playDiscoveryItem(item: SearchResult) {
  playResult(item)
}

function platformLabel(source?: string) {
  switch ((source || '').toLowerCase()) {
    case 'netease': return t('player.source_netease')
    case 'qq': return t('player.source_qq')
    case 'bilibili': return t('player.source_bilibili')
    case 'youtube': return t('player.source_youtube')
    case 'subsonic': return t('player.source_server')
    case 'mod': return t('mods.source')
    case 'local': return t('player.source_local')
    default: return source || ''
  }
}

// 与首页同一套卡片分类：歌单和专辑进歌单详情页，歌手进创作者页，其余能播放的当歌曲
function youtubeShelfTarget(item: HomeFeedItem): CollectionMenuTarget | null {
  const kind = youtubeHomeItemKind(item)
  const browseId = item.browseId?.trim()
  if (!kind || kind === 'track' || !browseId) return null
  const isArtist = kind === 'artist'
  return {
    route: isArtist
      ? { name: 'youtube-artist', params: { browseId }, query: { name: item.title, cover: item.coverUrl, subtitle: item.subtitle } }
      : { name: 'youtube-playlist', params: { browseId } },
    webUrl: collectionWebUrl('youtube', isArtist ? 'artist' : kind === 'album' ? 'album' : 'playlist', browseId),
    subject: isArtist
      ? { platform: 'youtube', kind: 'artist', id: browseId, title: item.title, coverUrl: item.coverUrl }
      : youtubeCollection(browseId, undefined, { title: item.title, coverUrl: item.coverUrl, creator: item.subtitle }),
  }
}

// 歌曲卡片与首页同一套转换：副标题拆出歌手和专辑，不把“歌曲 • 歌手 • 播放量”整段当歌手
function openYoutubeShelfMenu(event: MouseEvent, item: HomeFeedItem, shelfTitle: string) {
  const target = youtubeShelfTarget(item)
  if (target) {
    collectionMenuRef.value?.open(event, target)
    return
  }
  const track = homeFeedItemToTrack(item, shelfTitle)
  if (track) trackMenuRef.value?.open(event, track)
}

function goToYoutubeShelfItem(item: HomeFeedItem, shelfTitle: string) {
  const target = youtubeShelfTarget(item)
  if (target) {
    void router.push(target.route)
    return
  }
  const track = homeFeedItemToTrack(item, shelfTitle)
  if (track) void player.play(track)
}

// 初始化
onMounted(() => {
  // 首次加载网易云精品歌单
  if (qualityPlaylists.value.length === 0) {
    void loadQualityByTag('tag_all')
  }
  if (activeTab.value === 'bilibili') void loadDiscoveryShelves('bilibili')
  if (activeTab.value === 'youtube') void loadYoutubeDiscovery()
})
</script>

<template>
  <div class="explore-view">
    <header class="page-head">
      <h1 class="page-title">{{ t('explore.title') }}</h1>
      <ModBarButtons place="explore.top" />
    </header>

    <!-- 搜索栏 -->
    <div class="search-bar" :class="{ focused: isFocused }">
      <span class="material-symbols-rounded search-icon">search</span>
      <input
        v-model="searchQuery"
        type="text"
        :placeholder="searchPlaceholder"
        data-shortcut-search
        @focus="isFocused = true"
        @blur="isFocused = false"
        @keydown.enter="isImeKey($event) || rememberSearch()"
      />
      <button v-if="searchQuery" class="clear-btn" :title="t('common.clear')" :aria-label="t('common.clear')" @click="searchQuery = ''; searchStore.clear()">
        <span class="material-symbols-rounded" style="font-size: 20px">close</span>
      </button>
    </div>

    <!-- 三平台 Tab -->
    <div class="platform-tabs">
      <button
        v-for="tab in platformTabs"
        :key="tab.key"
        class="platform-tab"
        :class="{ active: activeTab === tab.key }"
        @click="activeTab = tab.key"
      >
        <span v-if="tab.icon" class="tab-icon" :style="{ maskImage: `url(${tab.icon})` }"></span>
        <ModIconView v-else-if="tab.modIcon" class="tab-symbol" :icon="tab.modIcon" :selected="activeTab === tab.key" :size="20" />
        <span v-else class="material-symbols-rounded tab-symbol">{{ tab.symbol }}</span>
        <span class="tab-label">{{ tab.label }}</span>
      </button>
    </div>

    <!-- 分类：网易云 歌曲/歌单/歌手，YouTube Music 歌曲/视频/专辑/精选歌单/社区歌单/创作者，B 站 歌曲/视频/创作者 -->
    <div v-if="kindOptions.length > 1" class="kind-chips" role="tablist">
      <button
        v-for="kind in kindOptions"
        :key="kind"
        class="kind-chip"
        role="tab"
        :aria-selected="activeKind === kind"
        :class="{ active: activeKind === kind }"
        @click="selectKind(kind)"
      >
        <span class="material-symbols-rounded">{{ KIND_ICONS[kind] }}</span>
        {{ t(`explore.kind_${kind}`) }}
      </button>
    </div>

    <div v-if="!isSearching && activeTab !== 'link' && searchHistory.visible.length > 0" class="search-history">
      <div class="search-history-header">
        <span class="search-history-title">{{ t('explore.search_history') }}</span>
        <button class="search-history-clear" @click="searchHistory.clear()">{{ t('explore.clear_search_history') }}</button>
      </div>
      <div class="tag-flow">
        <button v-for="keyword in searchHistory.visible" :key="keyword" class="tag-chip" @click="searchFromHistory(keyword)">
          {{ keyword }}
        </button>
      </div>
    </div>

    <ModPlaceCards v-if="!isSearching" place="explore.top" />

    <!-- 切到别的标签再回来，内容和选的分类都还在 -->
    <KeepAlive :max="8">
      <ModExplorePane
        v-if="modTab && !modLink"
        :key="modTab.key"
        :tab="modTab"
        :query="searchQuery"
        :focus="modFocus"
        @search="searchFromHistory"
      />
    </KeepAlive>

    <!-- 加载状态 -->
    <ModLinkResult v-if="modLink" :url="modLink" />
    <template v-else-if="activeTab.startsWith('mod:')" />
    <ServerExplorePane v-else-if="activeTab === 'server'" :query="searchQuery" />
    <div v-else-if="searchStore.isSearching" class="loading-state">
      <span class="material-symbols-rounded spinning">progress_activity</span>
    </div>

    <!-- 搜索结果 -->
    <div v-else-if="isSearching && searchStore.items.length > 0" class="search-results">
      <template v-for="(item, index) in searchStore.items" :key="resultKey(item, index)">
        <div v-if="item.kind === 'notice'" class="link-notice" role="status">
          <span class="material-symbols-rounded">{{ item.reason === 'no_link' ? 'link_off' : 'info' }}</span>
          <div>
            <strong>{{ t(`explore.link_${item.reason}_title`) }}</strong>
            <p>{{ t(`explore.link_${item.reason}_desc`) }}</p>
          </div>
        </div>
        <div
          v-else
          class="result-item"
          :class="{ playing: item.kind === 'song' && player.currentTrack?.id === item.id }"
          role="button"
          tabindex="0"
          data-press
          @click="openResult(item)"
          @contextmenu="openResultMenu($event, item)"
        >
          <div class="result-cover" :class="{ round: item.kind === 'artist' }">
            <BilibiliCoverImage v-if="item.cover_url" :src="item.cover_url" :thumbnail="[88, 88]" loading="lazy">
              <span class="material-symbols-rounded filled">{{ item.kind === 'song' ? 'music_note' : item.kind === 'artist' ? 'person' : 'queue_music' }}</span>
            </BilibiliCoverImage>
            <span v-else class="material-symbols-rounded filled">{{ item.kind === 'song' ? 'music_note' : item.kind === 'artist' ? 'person' : 'queue_music' }}</span>
          </div>
          <div class="result-info">
            <template v-if="item.kind === 'song'">
              <div class="result-title">{{ item.title }}</div>
              <div class="result-meta">{{ item.artist }}<span v-if="item.album && !item.album.startsWith('Bilibili|')"> · {{ item.album }}</span></div>
            </template>
            <template v-else>
              <div class="result-title">{{ collectionName(item) || t(item.kind === 'artist' ? 'explore.kind_artists' : 'explore.kind_playlists') }}</div>
              <div class="result-meta">{{ collectionMeta(item) }}</div>
            </template>
          </div>
          <template v-if="item.kind === 'song'">
            <div v-if="activeTab === 'link'" class="result-source">{{ platformLabel(item.source) }}</div>
            <div class="result-duration">{{ item.duration_ms ? formatDuration(item.duration_ms) : '' }}</div>
          </template>
          <span v-else class="material-symbols-rounded result-chevron">chevron_right</span>
        </div>
      </template>
      <div v-if="searchStore.hasMore" ref="loadMoreSentinel" class="load-more-state">
        <span v-if="searchStore.isLoadingMore" class="material-symbols-rounded spinning small">progress_activity</span>
      </div>
    </div>

    <!-- 搜索失败：与无结果区分开，并允许重试 -->
    <div v-else-if="isSearching && searchStore.error" class="empty-state" style="padding: 40px 0">
      <span class="material-symbols-rounded" style="font-size: 32px; opacity: 0.4">wifi_off</span>
      <p class="empty-desc failure-desc" style="margin-top: 8px">{{ searchFailureText }}</p>
      <button class="retry-btn" @click="retrySearch">{{ t('player.retry') }}</button>
    </div>

    <!-- 搜索无结果 -->
    <div v-else-if="isSearching && searchStore.items.length === 0" class="empty-state" style="padding: 40px 0">
      <span class="material-symbols-rounded" style="font-size: 32px; opacity: 0.4">search_off</span>
      <p class="empty-desc" style="margin-top: 8px">{{ t('player.no_results') }}</p>
    </div>

    <!-- 默认内容（按平台） -->
    <template v-else>

      <!-- 网易云 Tab：Tag 选择 + 精品歌单 -->
      <template v-if="activeTab === 'netease'">
        <div class="tag-section">
          <div class="tag-flow">
            <button
              v-for="tagKey in visibleTags"
              :key="tagKey"
              class="tag-chip"
              :class="{ active: selectedTag === tagKey }"
              @click="loadQualityByTag(tagKey)"
            >
              {{ t(`explore.${tagKey}`) }}
            </button>
          </div>
        </div>

        <!-- 精品歌单网格 -->
        <div v-if="isLoadingPlaylists" class="loading-state">
          <span class="material-symbols-rounded spinning">progress_activity</span>
        </div>
        <div v-else-if="qualityPlaylists.length > 0" class="playlist-grid">
          <div
            v-for="pl in qualityPlaylists"
            :key="pl.id"
            class="playlist-card"
            role="button" tabindex="0" data-press
            @click="goToPlaylist(pl)"
            @contextmenu="collectionMenuRef?.open($event, { route: { name: 'netease-playlist', params: { id: pl.id } }, webUrl: collectionWebUrl('netease', 'playlist', pl.id) }, platformPlaylistFavoriteTarget('netease', pl))"
          >
            <div class="playlist-cover">
              <BilibiliCoverImage v-if="pl.coverUrl" :src="pl.coverUrl" loading="lazy">
                <span class="material-symbols-rounded filled">queue_music</span>
              </BilibiliCoverImage>
              <span v-else class="material-symbols-rounded filled">queue_music</span>
            </div>
            <div class="playlist-name">{{ pl.name }}</div>
            <div v-if="pl.trackCount" class="playlist-count">{{ t('library.track_count', { count: pl.trackCount }) }}</div>
          </div>
        </div>
      </template>

      <!-- 链接 Tab：粘贴分享链接识别 -->
      <template v-else-if="activeTab === 'link'">
        <div class="platform-hero link">
          <span class="material-symbols-rounded hero-symbol">link</span>
          <div>
            <h2>{{ t('explore.link_title') }}</h2>
            <p>{{ t('explore.link_hint') }}</p>
          </div>
          <button class="hero-action" @click="pasteLink">
            <span class="material-symbols-rounded">content_paste</span>{{ t('explore.link_paste') }}
          </button>
        </div>
        <div class="link-examples">
          <div v-for="example in ['netease', 'bilibili', 'youtube']" :key="example" class="link-example">
            <span class="tab-icon" :style="{ maskImage: `url(/icons/ic_${example}.svg)` }"></span>
            <div>
              <strong>{{ t(`settings.${example}_account`) }}</strong>
              <p>{{ t(`explore.link_example_${example}`) }}</p>
            </div>
          </div>
        </div>
      </template>

      <!-- B站 Tab：默认发现内容 -->
      <template v-else-if="activeTab === 'bilibili'">
        <div v-if="isLoadingBiliDiscovery" class="loading-state">
          <span class="material-symbols-rounded spinning">progress_activity</span>
        </div>
        <div v-else-if="biliDiscoveryShelves.length > 0" class="discovery-stack">
          <section v-for="shelf in biliDiscoveryShelves" :key="shelf.key" class="discovery-shelf">
            <div class="discovery-header">
              <div>
                <h2 class="section-title">{{ t(`${shelf.labelKey}_title`) }}</h2>
                <p>{{ t(`${shelf.labelKey}_subtitle`) }}</p>
              </div>
            </div>
            <div class="discovery-row">
              <div v-for="item in shelf.items" :key="item.id" class="discovery-card video" role="button" tabindex="0" data-press @click="playDiscoveryItem(item)" @contextmenu="trackMenuRef?.open($event, discoveryTrack(item))">
                <div class="discovery-cover wide">
                  <BilibiliCoverImage v-if="item.cover_url" :src="item.cover_url" :thumbnail="[336, 189]" loading="lazy">
                    <span class="material-symbols-rounded filled">movie</span>
                  </BilibiliCoverImage>
                  <span v-else class="material-symbols-rounded filled">movie</span>
                </div>
                <div class="discovery-title">{{ item.title }}</div>
                <div class="discovery-meta">{{ item.artist }}</div>
              </div>
            </div>
          </section>
        </div>
      </template>

      <!-- YouTube Tab：默认发现内容 -->
      <template v-else-if="activeTab === 'youtube'">
        <div v-if="youtubeFeedShelves.length > 0" class="discovery-stack">
          <section v-for="(shelf, shelfIndex) in youtubeFeedShelves" :key="shelf.continuationKey || `${shelfIndex}:${shelf.title}`" class="discovery-shelf">
            <div class="discovery-header">
              <h2 class="section-title">{{ shelf.title }}</h2>
            </div>
            <div class="discovery-row">
              <div v-for="item in shelf.items.slice(0, 10)" :key="item.browseId || item.videoId || item.title" class="discovery-card" role="button" tabindex="0" data-press @click="goToYoutubeShelfItem(item, shelf.title)" @contextmenu="openYoutubeShelfMenu($event, item, shelf.title)">
                <div class="discovery-cover">
                  <BilibiliCoverImage v-if="item.coverUrl" :src="item.coverUrl" loading="lazy">
                    <span class="material-symbols-rounded filled">music_note</span>
                  </BilibiliCoverImage>
                  <span v-else class="material-symbols-rounded filled">music_note</span>
                </div>
                <div class="discovery-title">{{ item.title }}</div>
                <div class="discovery-meta">{{ item.subtitle }}</div>
              </div>
            </div>
          </section>
        </div>

        <div v-else-if="recommend.homeFeedLoading || recommend.homeFeedLoadingMore || isLoadingYoutubeDiscovery" class="loading-state">
          <span class="material-symbols-rounded spinning">progress_activity</span>
        </div>
        <div v-else-if="youtubeDiscoveryShelves.length > 0" class="discovery-stack">
          <section v-for="shelf in youtubeDiscoveryShelves" :key="shelf.key" class="discovery-shelf">
            <div class="discovery-header">
              <div>
                <h2 class="section-title">{{ t(`${shelf.labelKey}_title`) }}</h2>
                <p>{{ t(`${shelf.labelKey}_subtitle`) }}</p>
              </div>
            </div>
            <div class="discovery-row">
              <div v-for="item in shelf.items" :key="item.id" class="discovery-card" role="button" tabindex="0" data-press @click="playDiscoveryItem(item)" @contextmenu="trackMenuRef?.open($event, discoveryTrack(item))">
                <div class="discovery-cover">
                  <BilibiliCoverImage v-if="item.cover_url" :src="item.cover_url" loading="lazy">
                    <span class="material-symbols-rounded filled">music_note</span>
                  </BilibiliCoverImage>
                  <span v-else class="material-symbols-rounded filled">music_note</span>
                </div>
                <div class="discovery-title">{{ item.title }}</div>
                <div class="discovery-meta">{{ item.artist }}</div>
              </div>
            </div>
          </section>
        </div>
      </template>

      <!-- 默认内容没取到：说明原因，网络恢复后点一下就能重来 -->
      <div v-if="emptyNotice" class="empty-state" style="padding: 40px 0">
        <span class="material-symbols-rounded" style="font-size: 32px; opacity: 0.4">{{ emptyNotice.icon }}</span>
        <p class="empty-desc failure-desc" style="margin-top: 8px">{{ emptyNotice.text }}</p>
        <button class="retry-btn" @click="reloadDefaultContent">{{ t('player.retry') }}</button>
      </div>
    </template>
    <TrackContextMenu ref="trackMenuRef" @play="playFromMenu" />
    <CollectionContextMenu ref="collectionMenuRef" />
  </div>
</template>

<style scoped lang="scss">
/* 探索页（Clean）：大标题 + 胶囊搜索 + 分段平台切换；内容限宽居中，与首页、详情页同一套留白 */
.explore-view {
  container-type: inline-size;
  padding: 22px clamp(18px, 3.2vw, 44px) 32px;

  > * { max-width: 1480px; margin-left: auto; margin-right: auto; }
}

/* 分段控件宽度随内容，靠左对齐（而不是被上面的居中规则挤到中间） */
.explore-view > .platform-tabs {
  margin-left: max(0px, calc((100% - 1480px) / 2));
  margin-right: auto;
}

.page-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

.page-title {
  font-size: calc(clamp(26px, 3.4cqi, 36px) * var(--text-scale));
  font-weight: 700;
  letter-spacing: -0.02em;
  margin-bottom: 18px;
}

/* 搜索栏 */
.search-bar {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 0 8px 0 16px;
  height: 46px;
  background: var(--md-surface-container-high);
  border-radius: var(--radius-full);
  transition: background var(--duration-short), box-shadow var(--duration-short);
  margin-bottom: 16px;

  &:hover:not(.focused) { background: color-mix(in srgb, var(--md-on-surface) 5%, var(--md-surface-container-high)); }

  &.focused {
    background: var(--md-surface-container-lowest);
    box-shadow: 0 0 0 2px var(--md-primary), var(--shadow-2);
  }

  .search-icon {
    color: var(--md-on-surface-variant);
    font-size: 22px;
    flex-shrink: 0;
  }

  input {
    flex: 1;
    border: none;
    background: none;
    color: var(--md-on-surface);
    font-size: var(--fs-14);
    outline: none;
    font-family: inherit;

    &::placeholder { color: var(--md-on-surface-variant); }
  }
}

.clear-btn {
  width: 32px;
  height: 32px;
  border-radius: var(--radius-full);
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--md-on-surface-variant);
  transition: background var(--duration-short);

  &:hover { background: var(--state-hover); }
}

/* 平台切换：Clean 分段胶囊（替代 M3 下划线 Tab），选中项抬成白色拇指 */
.platform-tabs {
  display: flex;
  gap: 2px;
  width: fit-content;
  max-width: 100%;
  margin-bottom: 18px;
  padding: 3px;
  overflow-x: auto;
  scrollbar-width: none;
  border-radius: var(--radius-full);
  background: var(--md-surface-container-high);

  &::-webkit-scrollbar { display: none; }
}

.platform-tab {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  height: 34px;
  padding: 0 16px 0 12px;
  font-size: var(--fs-13);
  font-weight: 500;
  color: var(--md-on-surface-variant);
  border-radius: var(--radius-full);
  transition: color var(--duration-short), background var(--duration-short), box-shadow var(--duration-short);
  cursor: pointer;
  user-select: none;
  position: relative;
  flex-shrink: 0;

  &:hover:not(.active) { color: var(--md-on-surface); }

  &.active {
    color: var(--md-on-surface);
    font-weight: 600;
    background: var(--md-surface-container-lowest);
    box-shadow: var(--shadow-1), 0 0 0 0.5px var(--hairline);

    .tab-icon { background: var(--md-primary); }
    .tab-symbol { color: var(--md-primary); }
  }
}

.tab-icon {
  display: block;
  width: 20px;
  height: 20px;
  background: var(--md-on-surface-variant);
  mask-size: contain;
  mask-repeat: no-repeat;
  mask-position: center;
  -webkit-mask-size: contain;
  -webkit-mask-repeat: no-repeat;
  -webkit-mask-position: center;
  flex-shrink: 0;
  transition: background var(--duration-short);

  &.large {
    width: 36px;
    height: 36px;
  }
}

.tab-label {
  white-space: nowrap;
}

.tab-symbol { font-size: 20px; }

/* 分类 chips */
.kind-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: -6px;
  margin-bottom: 18px;
}

.kind-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 32px;
  padding: 0 14px 0 10px;
  border-radius: var(--radius-full);
  border: 0;
  background: var(--md-surface-container-high);
  color: var(--md-on-surface);
  font-size: var(--fs-13);
  font-weight: 500;
  transition: background var(--duration-short) var(--ease-standard), color var(--duration-short) var(--ease-standard), border-color var(--duration-short) var(--ease-standard);

  .material-symbols-rounded { font-size: 18px; }
  &:hover:not(.active) { background: color-mix(in srgb, var(--md-on-surface) 6%, var(--md-surface-container-high)); }
  &.active {
    background: color-mix(in srgb, var(--md-primary) 14%, var(--md-surface-container-low));
    color: var(--md-on-primary-container);
    box-shadow: inset 0 0 0 1.5px color-mix(in srgb, var(--md-primary) 60%, transparent);
    font-weight: 600;
  }
}

/* 链接识别 */
.hero-symbol {
  font-size: 34px;
  color: var(--platform-color);
}

.hero-action {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  height: 40px;
  padding: 0 18px 0 14px;
  border-radius: var(--radius-full);
  background: var(--md-primary);
  color: var(--md-on-primary);
  font-size: var(--fs-13);
  font-weight: 600;

  .material-symbols-rounded { font-size: 18px; }
  &:hover { opacity: 0.92; }
}

.link-examples {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: 12px;
}

.link-example {
  display: flex;
  gap: 12px;
  align-items: flex-start;
  padding: 14px 16px;
  border-radius: var(--radius-lg);
  background: var(--md-surface-container);

  .tab-icon { margin-top: 2px; background: var(--md-primary); }
  strong { font-size: var(--fs-13); }
  p { margin-top: 4px; font-size: var(--fs-12); color: var(--md-on-surface-variant); line-height: 1.5; overflow-wrap: anywhere; }
}

.link-notice {
  display: flex;
  gap: 14px;
  align-items: flex-start;
  padding: 16px 18px;
  border-radius: var(--radius-lg);
  background: var(--md-surface-container);

  > .material-symbols-rounded { color: var(--md-primary); }
  strong { font-size: var(--fs-14); }
  p { margin-top: 4px; font-size: var(--fs-13); color: var(--md-on-surface-variant); }
}

/* Tag 选择区 */
.tag-section {
  margin-bottom: 20px;
}

.search-history {
  margin-bottom: 20px;
}

.search-history-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 10px;
}

.search-history-title {
  font-size: var(--fs-14);
  font-weight: 600;
  color: var(--md-on-surface-variant);
}

.search-history-clear {
  border: none;
  background: none;
  padding: 4px 8px;
  border-radius: 8px;
  font-size: var(--fs-12);
  color: var(--md-primary);
  cursor: pointer;

  &:hover {
    background: var(--md-surface-container-high);
  }
}

.tag-flow {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: 8px;
}

.tag-chip {
  height: 32px;
  padding: 0 14px;
  border-radius: 999px;
  font-size: var(--fs-13);
  font-weight: 500;
  border: 0;
  background: transparent;
  color: var(--md-on-surface-variant);
  cursor: pointer;
  transition: background var(--duration-short), color var(--duration-short);
  user-select: none;

  &:hover {
    background: var(--state-hover);
    color: var(--md-on-surface);
  }

  &.active {
    background: var(--md-inverse-surface);
    color: var(--md-inverse-on-surface);
    font-weight: 600;
  }
}

.expand-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
  font-weight: 600;
  padding: 4px 10px;
  border-radius: var(--radius-full);
  cursor: pointer;
  transition: background var(--duration-short), color var(--duration-short);

  &:hover {
    background: var(--state-hover);
    color: var(--md-on-surface);
  }
}

/* 歌单网格 */
.playlist-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(156px, 1fr));
  gap: 22px 18px;
}

.playlist-card {
  cursor: pointer;
  border-radius: var(--radius-md);
  overflow: hidden;
  transition: transform var(--duration-short) var(--ease-standard);

  &:hover { transform: translateY(-2px); }
}

.playlist-cover {
  aspect-ratio: 1;
  border-radius: var(--radius-md);
  background: var(--md-surface-variant);
  overflow: hidden;
  display: flex;
  align-items: center;
  justify-content: center;
  box-shadow: var(--shadow-1), inset 0 0 0 1px var(--hairline);
  transition: box-shadow 220ms var(--ease-emphasized);

  .playlist-card:hover & { box-shadow: var(--shadow-2), inset 0 0 0 1px var(--hairline); }

  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .material-symbols-rounded {
    font-size: 32px;
    opacity: 0.4;
  }
}

.playlist-name {
  font-size: var(--fs-12);
  font-weight: 500;
  margin-top: 6px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.playlist-count {
  font-size: var(--fs-11);
  color: var(--md-on-surface-variant);
  margin-top: 2px;
}


/* 多平台默认发现 */
.platform-hero {
  display: flex;
  align-items: center;
  gap: 16px;
  padding: 18px 20px;
  margin-bottom: 18px;
  border-radius: 24px;
  background:
    radial-gradient(circle at 14% 18%, color-mix(in srgb, var(--platform-color) 24%, transparent), transparent 36%),
    var(--md-surface-container);
  border: 1px solid color-mix(in srgb, var(--platform-color) 26%, var(--md-outline-variant));

  &.bilibili { --platform-color: #00a1d6; }
  &.youtube { --platform-color: #ff0033; }
  &.link { --platform-color: var(--md-primary); }

  .tab-icon { background: var(--platform-color); }

  h2 {
    font-size: 18px;
    font-weight: 700;
    margin-bottom: 3px;
  }

  p {
    font-size: var(--fs-13);
    color: var(--md-on-surface-variant);
  }
}

.discovery-stack {
  display: flex;
  flex-direction: column;
  gap: 24px;
}

.discovery-header {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  margin-bottom: 10px;

  p {
    margin-top: 2px;
    font-size: var(--fs-12);
    color: var(--md-on-surface-variant);
  }
}

.discovery-row {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(132px, 1fr));
  gap: 14px 12px;
}

.discovery-card {
  min-width: 0;
  cursor: pointer;
  border-radius: 14px;
  transition: transform var(--duration-short) var(--ease-standard);

  &:hover { transform: translateY(-2px); }
}

.discovery-cover {
  aspect-ratio: 1;
  border-radius: 14px;
  overflow: hidden;
  background: var(--md-surface-variant);
  display: flex;
  align-items: center;
  justify-content: center;

  &.wide { aspect-ratio: 16 / 9; }

  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .material-symbols-rounded { opacity: 0.45; }
}

.discovery-title {
  margin-top: 7px;
  font-size: var(--fs-12);
  font-weight: 700;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.discovery-meta {
  margin-top: 2px;
  font-size: var(--fs-11);
  color: var(--md-on-surface-variant);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 空状态 */
.empty-state {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  padding: 60px 0;
}

.empty-circle {
  width: 80px;
  height: 80px;
  border-radius: var(--radius-full);
  background: var(--md-surface-container);
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--md-on-surface-variant);
  margin-bottom: 20px;
  opacity: 0.6;
}

.empty-title {
  font-size: 18px;
  font-weight: 600;
  margin-bottom: 6px;
  color: var(--md-on-surface-variant);
}

.empty-desc {
  font-size: var(--fs-13);
  color: var(--md-on-surface-variant);
  opacity: 0.6;
}

/* 网易云风控提示是一整段说明，限制行宽并居中 */
.failure-desc {
  max-width: 520px;
  text-align: center;
  line-height: 1.5;
}

.retry-btn {
  margin-top: 12px;
  padding: 6px 18px;
  border: 1px solid var(--hairline);
  border-radius: var(--radius-full);
  background: transparent;
  color: var(--md-primary);
  font-size: var(--fs-13);
  cursor: pointer;
  transition: background var(--duration-short) var(--ease-standard);

  &:hover { background: color-mix(in srgb, var(--md-primary) 8%, transparent); }
}

/* 加载 & 搜索结果 */
.loading-state {
  display: flex;
  justify-content: center;
  padding: 40px 0;
  color: var(--md-on-surface-variant);
}

.spinning {
  font-size: 32px;
  animation: spin 1s linear infinite;
}

@keyframes spin { to { transform: rotate(360deg); } }

.search-results {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.result-item {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 14px;
  border-radius: var(--radius-lg);
  cursor: pointer;
  transition: background var(--duration-short);

  &:hover { background: var(--md-surface-container); }
  &:active { transform: scale(0.99); }
}

.result-cover {
  width: 44px;
  height: 44px;
  border-radius: var(--radius-sm);
  background: var(--md-surface-container-high);
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  overflow: hidden;
  color: var(--md-on-surface-variant);

  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
}

.result-info {
  flex: 1;
  min-width: 0;
}

.result-title {
  font-size: var(--fs-14);
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.result-meta {
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.result-source {
  font-size: var(--fs-11);
  font-weight: 500;
  color: var(--md-primary);
  padding: 2px 8px;
  border-radius: var(--radius-full);
  background: color-mix(in srgb, var(--md-primary) 10%, transparent);
  text-transform: capitalize;
  flex-shrink: 0;
}

.result-duration {
  font-size: var(--fs-12);
  font-weight: 600;
  color: var(--md-on-surface-variant);
  font-variant-numeric: tabular-nums;
  flex-shrink: 0;
}

.result-item.playing .result-title { color: var(--md-primary); }
.result-cover.round { border-radius: 50%; }
.result-chevron { font-size: 20px; opacity: 0.35; flex-shrink: 0; }

.load-more-state {
  display: flex;
  justify-content: center;
  min-height: 48px;
  padding: 12px 0;
  color: var(--md-on-surface-variant);
}

.spinning.small { font-size: 22px; }
</style>
