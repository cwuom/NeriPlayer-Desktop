<script setup lang="ts">
// 首页网易云分区「更多」打开的完整列表：歌曲分区按歌单详情展示，歌单分区按卡片网格展示。
// 每日推荐另有历史日期和推荐理由（对齐 Android NeteaseDailyRecommendScreen）
import { computed, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import AddToPlaylistDialog from '@/components/AddToPlaylistDialog.vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import CollectionContextMenu from '@/components/CollectionContextMenu.vue'
import LocateTrackFab from '@/components/LocateTrackFab.vue'
import TrackContextMenu from '@/components/TrackContextMenu.vue'
import TrackSelectionToolbar from '@/components/TrackSelectionToolbar.vue'
import TrackListHeader from '@/components/library/TrackListHeader.vue'
import { useDelayedFlag } from '@/composables/useDelayedFlag'
import { useLocateCurrentTrack } from '@/composables/useLocateCurrentTrack'
import { onNeteaseAccountChanged } from '@/composables/useNeteaseCloudSongs'
import { TODAY, useNeteaseHomeList } from '@/composables/useNeteaseHomeList'
import { useTrackActivation } from '@/composables/useTrackActivation'
import { useSelectionActions } from '@/composables/selection/useSelectionActions'
import { useTrackSelection } from '@/composables/useTrackSelection'
import { NETEASE_HOME_SECTIONS, type HomePlaylist } from '@/modules/library/neteaseHome'
import { platformPlaylistFavoriteTarget } from '@/modules/library/playlistFavorite'
import { dailyDateLabel } from '@/modules/netease/dailyRecommend'
import { homeSectionFailureText } from '@/modules/search/neteaseFailure'
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import { useAuthStore } from '@/stores/auth'
import { useDownloadStore } from '@/stores/download'
import { useHomeFeedStore } from '@/stores/homeFeed'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import { collectionWebUrl } from '@/utils/collectionLinks'
import { formatTrackDuration } from '@/utils/timeFormat'
import { isImeKey } from '@/modules/shortcuts/imeKey'

defineOptions({ name: 'NeteaseHomeListView' })

const route = useRoute()
const router = useRouter()
const player = usePlayerStore()
const auth = useAuthStore()
const downloads = useDownloadStore()
const homeFeed = useHomeFeedStore()
const toast = useToastStore()
const { onTrackClick, onTrackDoubleClick } = useTrackActivation()
const { t, locale } = useI18n()

// 路由只放行列表里有的分区，换分区时页面会重新挂载
const definition = NETEASE_HOME_SECTIONS.find(section => section.key === route.params.source) ?? NETEASE_HOME_SECTIONS[0]
const isSongs = definition.kind === 'songs'

function failureText(error: unknown): string {
  const failure = homeSectionFailureText(error)
  return t(failure.key, failure.params ?? {})
}

const list = useNeteaseHomeList(
  definition.key,
  () => homeFeed.sections[definition.key],
  error => toast.error(failureText(error)),
)
const { content, loading, refreshing, error, dates, selectedDate, shownDate } = list
const loadingSlow = useDelayedFlag(loading)

const loginRequired = computed(() => definition.requiresLogin && !auth.netease.loggedIn)
watch(loginRequired, (required) => {
  if (required) list.reset()
  else void list.start()
}, { immediate: true })
onNeteaseAccountChanged(() => { if (!loginRequired.value) void list.start() })

const title = computed(() => shownDate.value === TODAY
  ? t(definition.titleKey) : t('home.daily_history_title', { date: dailyDateLabel(shownDate.value) }))
const songs = computed(() => content.value.songs)
const searchQuery = ref('')
const visibleSongs = computed(() => filterAndRank(searchQuery.value, songs.value, trackSearchTokens))
const visiblePlaylists = computed(() => filterAndRank(searchQuery.value, content.value.playlists, playlist => [playlist.name]))
const itemCount = computed(() => isSongs ? songs.value.length : content.value.playlists.length)
const visibleCount = computed(() => isSongs ? visibleSongs.value.length : visiblePlaylists.value.length)
const heroCover = computed(() => songs.value.find(song => song.coverUrl)?.coverUrl ?? '')
const totalDuration = computed(() => {
  const minutes = Math.floor(songs.value.reduce((sum, song) => sum + (song.durationMs || 0), 0) / 60_000)
  const rest = `${minutes % 60}${t('common.minute_short')}`
  return minutes >= 60 ? `${Math.floor(minutes / 60)}${t('common.hour_short')} ${rest}` : rest
})
const playCountFormat = computed(() => new Intl.NumberFormat(locale.value, { notation: 'compact', maximumFractionDigits: 1 }))

const {
  selectionMode, selectedIds, selectedItems, visibleSelectedCount, allVisibleSelected,
  enterSelectionMode, leaveSelectionMode, toggleSelected, toggleSelectAllVisible, invertSelectionVisible, pruneSelection,
} = useTrackSelection(songs, visibleSongs)
const { playSelectedNext, favoriteSelected, finishSelection } = useSelectionActions(selectedItems, leaveSelectionMode)
watch(songs, () => pruneSelection())

const trackMenuRef = ref<InstanceType<typeof TrackContextMenu> | null>(null)
const playlistMenuRef = ref<InstanceType<typeof CollectionContextMenu> | null>(null)
const showAddToPlaylist = ref(false)
const addTargets = ref<TrackInfo[]>([])

const viewRef = ref<HTMLElement | null>(null)
const { fabVisible, locate } = useLocateCurrentTrack({
  containerRef: viewRef,
  currentKey: computed(() => {
    const id = player.currentTrack?.id
    return id && visibleSongs.value.some(song => song.id === id) ? id : null
  }),
  suppressed: selectionMode,
})

/** 搜索只用来定位歌曲：点击后仍按完整列表排队，从这首开始播放 */
function playTrack(track: TrackInfo) {
  if (selectionMode.value) toggleSelected(track.id)
  else player.playAll(songs.value, track.id)
}

function openTrackMenu(event: MouseEvent, track: TrackInfo) {
  if (selectionMode.value) toggleSelected(track.id)
  else trackMenuRef.value?.open(event, track)
}

/** 批量操作取走当前选中的歌并退出多选 */
function takeSelection(): TrackInfo[] {
  const targets = [...selectedItems.value]
  leaveSelectionMode()
  return targets
}

function playSelected() {
  const targets = takeSelection()
  if (targets.length) player.playAll(targets)
}

function addSelectedToPlaylist() {
  addTargets.value = [...selectedItems.value]
  showAddToPlaylist.value = addTargets.value.length > 0
}

const playlistRoute = (playlist: HomePlaylist) => ({ name: 'netease-playlist', params: { id: playlist.id } })

function openPlaylistMenu(event: MouseEvent, playlist: HomePlaylist) {
  playlistMenuRef.value?.open(
    event,
    { route: playlistRoute(playlist), webUrl: collectionWebUrl('netease', 'playlist', playlist.id) },
    platformPlaylistFavoriteTarget('netease', playlist),
  )
}
</script>

<template>
  <div ref="viewRef" class="detail-view">
    <header class="detail-header" data-tauri-drag-region>
      <button type="button" class="back-btn" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
      <div v-if="itemCount > 0" class="header-search">
        <span class="material-symbols-rounded search-icon" aria-hidden="true">search</span>
        <input v-model="searchQuery" class="search-input" :placeholder="t(isSongs ? 'player.search_tracks' : 'home.search_playlists')" :aria-label="t(isSongs ? 'player.search_tracks' : 'home.search_playlists')" @keydown.esc="isImeKey($event) || (searchQuery = '')" />
      </div>
    </header>

    <div v-if="loginRequired && auth.statusChecked" class="state-center">
      <span class="material-symbols-rounded" aria-hidden="true">account_circle</span>
      <p>{{ t('home.recommend_login_required') }}</p>
    </div>

    <template v-else>
      <section class="detail-hero">
        <div v-if="isSongs" class="hero-cover" aria-hidden="true">
          <BilibiliCoverImage v-if="heroCover" :src="heroCover" />
          <span v-else class="material-symbols-rounded filled">{{ definition.icon }}</span>
        </div>
        <div class="hero-info">
          <Transition name="fade" mode="out-in"><h1 :key="title" class="hero-title">{{ title }}</h1></Transition>
          <p v-if="itemCount > 0" class="hero-meta">
            <template v-if="isSongs">{{ t('player.track_count', { count: itemCount }) }} · {{ totalDuration }}</template>
            <template v-else>{{ t('library.playlist_count', { count: itemCount }) }}</template>
          </p>
          <div class="hero-actions">
            <template v-if="isSongs">
              <button type="button" class="play-all-btn" :disabled="!songs.length" @click="player.playAll(songs)">
                <span class="material-symbols-rounded filled">play_arrow</span>{{ t('player.play_all') }}
              </button>
              <button type="button" class="hero-icon-btn" :disabled="!songs.length" :title="t('player.shuffle_play')" :aria-label="t('player.shuffle_play')" @click="player.shufflePlay(songs)">
                <span class="material-symbols-rounded">shuffle</span>
              </button>
              <button type="button" class="hero-icon-btn" :disabled="!songs.length" :title="t('common.multi_select')" :aria-label="t('common.multi_select')" @click="enterSelectionMode()">
                <span class="material-symbols-rounded">checklist</span>
              </button>
            </template>
            <button type="button" class="hero-icon-btn" :disabled="loading || refreshing" :title="t('home.refresh_list')" :aria-label="t('home.refresh_list')" @click="list.reload()">
              <span class="material-symbols-rounded" :class="{ 'refresh-spin': refreshing }">refresh</span>
            </button>
          </div>
        </div>
      </section>

      <Transition name="fade">
        <div v-if="dates.length" class="date-row" role="group" :aria-label="t('home.daily_history_label')">
          <button
            v-for="date in [TODAY, ...dates]"
            :key="date"
            type="button"
            class="date-chip"
            :class="{ active: selectedDate === date }"
            :aria-pressed="selectedDate === date"
            @click="list.selectDate(date)"
          >{{ date === TODAY ? t('home.daily_history_today') : dailyDateLabel(date) }}</button>
        </div>
      </Transition>

      <div v-if="loading" class="state-center">
        <template v-if="loadingSlow">
          <span class="material-symbols-rounded spinning">progress_activity</span>
          <p>{{ t('player.loading') }}</p>
        </template>
      </div>
      <div v-else-if="error" class="state-center">
        <span class="material-symbols-rounded" aria-hidden="true">error</span>
        <p>{{ failureText(error) }}</p>
        <button type="button" class="retry-btn" @click="list.reload()">{{ t('player.retry') }}</button>
      </div>
      <div v-else-if="visibleCount === 0" class="state-center">
        <p>{{ t(itemCount > 0 ? 'player.no_results' : 'home.no_recommendations') }}</p>
      </div>

      <Transition v-else-if="isSongs" name="fade" mode="out-in">
        <div :key="shownDate" class="list-body" :class="{ busy: refreshing && selectedDate !== shownDate }">
          <TrackSelectionToolbar
            v-if="selectionMode"
            :selected-count="selectedItems.length"
            :tracks="selectedItems"
            :visible-selected-count="visibleSelectedCount"
            :all-visible-selected="allVisibleSelected"
            @select-all="toggleSelectAllVisible"
            @invert-selection="invertSelectionVisible"
            @play="playSelected"
            @play-next="playSelectedNext"
            @favorite="favoriteSelected"
            @queue="takeSelection().forEach(track => player.addToQueueEnd(track))"
            @playlist="addSelectedToPlaylist"
            @download="takeSelection().forEach(track => void downloads.downloadTrack(track))"
            @exit="leaveSelectionMode"
          />
          <TrackListHeader album more />
          <div class="track-list">
            <div
              v-for="(track, index) in visibleSongs"
              :key="track.id"
              class="track-item"
              :class="{ active: player.currentTrack?.id === track.id, selected: selectionMode && selectedIds.has(track.id), 'selection-mode': selectionMode }"
              :data-track-key="track.id"
              @click="onTrackClick($event, () => playTrack(track), selectionMode)"
              @dblclick="onTrackDoubleClick($event, () => playTrack(track), selectionMode)"
              @pointerenter="player.prefetchIntent(track)"
              @focusin="player.prefetchIntent(track)"
              @contextmenu.prevent.stop="openTrackMenu($event, track)"
            >
              <button v-if="selectionMode" type="button" class="track-select" :title="t('download.select')" :aria-label="t('download.select')" :aria-pressed="selectedIds.has(track.id)" @click.stop="onTrackClick($event, () => toggleSelected(track.id), true)">
                <span class="material-symbols-rounded filled">{{ selectedIds.has(track.id) ? 'check_circle' : 'radio_button_unchecked' }}</span>
              </button>
              <div v-else class="track-index">
                <div v-if="player.currentTrack?.id === track.id && player.isPlaying" class="equalizer-bars"><span class="bar" /><span class="bar" /><span class="bar" /></div>
                <span v-else class="index-num">{{ index + 1 }}</span>
              </div>
              <div class="track-cover">
                <BilibiliCoverImage v-if="track.coverUrl" :src="track.coverUrl" loading="lazy" />
                <span v-else class="material-symbols-rounded filled">music_note</span>
              </div>
              <div class="track-info" role="button" tabindex="0" data-press>
                <div class="track-title">{{ track.title }}</div>
                <div class="track-meta">
                  <span v-if="content.reasons[track.id]" class="track-reason">{{ content.reasons[track.id] }}</span>{{ track.artist }}<span v-if="track.album" class="track-meta-album"> · {{ track.album }}</span>
                </div>
              </div>
              <div class="track-album">{{ track.album }}</div>
              <div class="track-duration">{{ formatTrackDuration(track.durationMs) }}</div>
              <button v-if="!selectionMode" type="button" class="track-more" :title="t('player.more_options')" :aria-label="t('player.more_options')" @click.stop="openTrackMenu($event, track)">
                <span class="material-symbols-rounded">more_vert</span>
              </button>
            </div>
          </div>
        </div>
      </Transition>

      <div v-else class="playlist-grid">
        <button
          v-for="playlist in visiblePlaylists"
          :key="playlist.id"
          type="button"
          class="playlist-card"
          @click="router.push(playlistRoute(playlist))"
          @contextmenu.prevent="openPlaylistMenu($event, playlist)"
        >
          <span class="playlist-cover">
            <span class="material-symbols-rounded" aria-hidden="true">queue_music</span>
            <BilibiliCoverImage v-if="playlist.coverUrl" :src="playlist.coverUrl" :alt="playlist.name" loading="lazy" />
            <span v-if="playlist.playCount > 0" class="playlist-plays">{{ playCountFormat.format(playlist.playCount) }}</span>
          </span>
          <span class="playlist-name" :title="playlist.name">{{ playlist.name }}</span>
          <span v-if="playlist.trackCount > 0" class="playlist-meta">{{ t('player.track_count', { count: playlist.trackCount }) }}</span>
        </button>
      </div>
    </template>

    <LocateTrackFab :visible="fabVisible" :label="t('player.locate_current')" @click="locate" />
    <TrackContextMenu ref="trackMenuRef" selectable @play="playTrack" @select="enterSelectionMode" />
    <CollectionContextMenu ref="playlistMenuRef" />
    <AddToPlaylistDialog v-model:open="showAddToPlaylist" :track="null" :tracks="addTargets" @added="finishSelection" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.date-row {
  display: flex;
  gap: 8px;
  margin-bottom: 12px;
  padding: 2px;
  overflow-x: auto;
  overscroll-behavior-x: contain;
  scrollbar-width: none;

  &::-webkit-scrollbar { display: none; }
}

.date-chip {
  flex-shrink: 0;
  height: 32px;
  padding: 0 14px;
  border-radius: var(--radius-full);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  transition: background var(--duration-short), color var(--duration-short);

  &:hover { color: var(--md-on-surface); }
  &.active { background: var(--md-primary); color: var(--md-on-primary); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
}

.list-body {
  transition: opacity var(--duration-short);

  /* 正在换到另一天：先压暗旧列表，加载好再整体换掉 */
  &.busy { opacity: 0.5; }
}

.track-reason {
  display: inline-block;
  max-width: 60%;
  margin-right: 6px;
  padding: 0 6px;
  overflow: hidden;
  border-radius: 5px;
  background: color-mix(in srgb, var(--md-primary) 12%, transparent);
  color: var(--md-primary);
  font-size: var(--fs-11);
  font-weight: 600;
  line-height: 1.6;
  text-overflow: ellipsis;
  vertical-align: bottom;
}

.refresh-spin { animation: refresh-spin 1s linear infinite; }
@keyframes refresh-spin { to { transform: rotate(360deg); } }

.playlist-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(148px, 1fr));
  gap: 22px 18px;
  padding: 6px 2px 24px;
}

.playlist-card {
  display: flex;
  flex-direction: column;
  min-width: 0;
  border-radius: var(--radius-md);
  text-align: left;

  &:hover .playlist-cover { transform: translateY(-3px); box-shadow: var(--shadow-2); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 4px; }
}

.playlist-cover {
  position: relative;
  display: grid;
  place-items: center;
  aspect-ratio: 1;
  overflow: hidden;
  border-radius: var(--radius-md);
  background: var(--md-surface-variant);
  box-shadow: var(--shadow-1), inset 0 0 0 1px var(--hairline);
  transition: transform 220ms var(--ease-emphasized), box-shadow 220ms var(--ease-emphasized);

  > .material-symbols-rounded { font-size: 32px; opacity: 0.4; }
  :deep(img) { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
}

.playlist-plays {
  position: absolute;
  top: 8px;
  right: 8px;
  padding: 2px 8px;
  border-radius: var(--radius-full);
  background: rgb(0 0 0 / 0.38);
  -webkit-backdrop-filter: blur(8px);
  backdrop-filter: blur(8px);
  color: #fff;
  font-size: var(--fs-11);
  font-weight: 600;
}

.playlist-name, .playlist-meta { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.playlist-name { margin-top: 10px; font-size: var(--fs-14); font-weight: 600; }
.playlist-meta { margin-top: 3px; font-size: var(--fs-12); color: var(--md-on-surface-variant); }

@media (prefers-reduced-motion: reduce) { .refresh-spin { animation: none; } }
</style>
