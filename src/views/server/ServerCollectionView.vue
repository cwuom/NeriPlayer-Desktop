<script setup lang="ts">
// 服务器专辑与歌单详情
import { computed, ref, useTemplateRef } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRoute, useRouter } from 'vue-router'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import LocateTrackFab from '@/components/LocateTrackFab.vue'
import PlaylistSortButton from '@/components/library/PlaylistSortButton.vue'
import ServerDetailState from '@/components/server/ServerDetailState.vue'
import ServerSongList from '@/components/server/ServerSongList.vue'
import { useServerDetail } from '@/components/server/useServerDetail'
import { usePlaylistSort } from '@/composables/library/usePlaylistSort'
import { useLocateCurrentTrack } from '@/composables/useLocateCurrentTrack'
import { serverArtistSearchRoute } from '@/modules/server/routes'
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import { useShownPlaylist } from '@/stores/mods/app/lists'
import { usePlayerStore } from '@/stores/player'

defineOptions({ name: 'ServerCollectionView' })

const props = defineProps<{ isPlaylist?: boolean }>()

const { t } = useI18n()
const route = useRoute()
const router = useRouter()
const player = usePlayerStore()

const { page, title, coverUrl, fallbackArtist, ready, loading, error, load } = useServerDetail(
  props.isPlaylist ? 'playlist' : 'album',
  page => page.albums[0],
)

const search = ref('')
// 专辑页没有排序按钮，又可能和歌单同号，键要分开
const playlistSort = usePlaylistSort(`${props.isPlaylist ? 'server' : 'server-album'}:${String(route.params.profileId)}/${String(route.params.id)}`)
/** 模组整理过的样子，没有模组要整理时就是原来那一份 */
const tracks = playlistSort.apply(useShownPlaylist(
  () => ({ source: 'server', id: `${String(route.params.profileId)}/${String(route.params.id)}`, title: title.value }), () => page.value.songs,
))
const filtered = computed(() => filterAndRank(search.value, tracks.value, trackSearchTokens))
const artist = computed(() => page.value.albums[0]?.artist || fallbackArtist.value)
const totalDuration = computed(() => {
  const minutes = Math.floor(tracks.value.reduce((sum, track) => sum + track.durationMs, 0) / 60_000)
  const hours = Math.floor(minutes / 60)
  return hours
    ? `${hours}${t('common.hour_short')} ${minutes % 60}${t('common.minute_short')}`
    : `${minutes}${t('common.minute_short')}`
})

const songList = useTemplateRef<InstanceType<typeof ServerSongList>>('songList')
const viewRef = ref<HTMLElement | null>(null)
const { fabVisible, locate } = useLocateCurrentTrack({
  containerRef: viewRef,
  currentKey: computed(() => filtered.value.find(track => track.id === player.currentTrack?.id)?.id ?? null),
  suppressed: computed(() => songList.value?.selectionMode ?? false),
  ensureRendered: key => songList.value?.ensureRendered(key) ?? false,
})
</script>

<template>
  <div ref="viewRef" class="detail-view">
    <header class="detail-header" data-tauri-drag-region>
      <button type="button" class="back-btn" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
      <div v-if="tracks.length" class="header-search">
        <span class="material-symbols-rounded search-icon">search</span>
        <input v-model="search" class="search-input" :placeholder="t('player.search_tracks')" :aria-label="t('player.search_tracks')" />
      </div>
    </header>

    <section class="detail-hero">
      <div class="hero-cover">
        <BilibiliCoverImage v-if="coverUrl" :src="coverUrl">
          <span class="material-symbols-rounded filled server-hero-icon">{{ isPlaylist ? 'queue_music' : 'album' }}</span>
        </BilibiliCoverImage>
        <span v-else class="material-symbols-rounded filled server-hero-icon">{{ isPlaylist ? 'queue_music' : 'album' }}</span>
      </div>
      <div class="hero-info">
        <h1 class="hero-title">{{ title }}</h1>
        <p v-if="artist && isPlaylist" class="hero-creator">{{ artist }}</p>
        <p v-else-if="artist" class="hero-creator">
          <button type="button" class="server-artist-link" @click="router.push(serverArtistSearchRoute(artist))">{{ artist }}</button>
        </p>
        <p v-if="tracks.length" class="hero-meta">{{ t('player.track_count', { count: tracks.length }, tracks.length) }} · {{ totalDuration }}</p>
        <div class="hero-actions">
          <button type="button" class="play-all-btn" :disabled="!tracks.length" @click="player.playAll(tracks)">
            <span class="material-symbols-rounded filled">play_arrow</span>{{ t('player.play_all') }}
          </button>
          <button type="button" class="hero-icon-btn" :disabled="!tracks.length" :title="t('player.shuffle_play')" :aria-label="t('player.shuffle_play')" @click="player.shufflePlay(tracks)">
            <span class="material-symbols-rounded">shuffle</span>
          </button>
          <PlaylistSortButton v-if="isPlaylist" :sort="playlistSort" />
          <button type="button" class="hero-icon-btn" :disabled="!filtered.length" :title="t('common.multi_select')" :aria-label="t('common.multi_select')" @click="songList?.enterSelectionMode()">
            <span class="material-symbols-rounded">checklist</span>
          </button>
          <button type="button" class="hero-icon-btn" :disabled="loading" :title="t('server.refresh')" :aria-label="t('server.refresh')" @click="load(true)">
            <span class="material-symbols-rounded" :class="{ spinning: loading }">{{ loading ? 'progress_activity' : 'refresh' }}</span>
          </button>
        </div>
      </div>
    </section>

    <ServerDetailState :ready="ready" :empty="!tracks.length" :error="error" :empty-text="t('player.empty_playlist')" @retry="load(true)" />
    <template v-if="tracks.length">
      <div v-if="!filtered.length" class="state-center"><p>{{ t('player.no_results') }}</p></div>
      <ServerSongList
        v-else
        ref="songList"
        :tracks="filtered"
        :queue="tracks"
        :reset-key="`${String(route.params.id)}:${search}`"
        :hide-album="!isPlaylist"
        :sort="playlistSort"
      />
    </template>

    <LocateTrackFab :visible="fabVisible" :label="t('player.locate_current')" @click="locate" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.detail-view { --server-selection-top: calc(var(--titlebar-height, 48px) + 4px); }

.server-hero-icon { font-size: 48px; opacity: 0.3; }

.server-artist-link {
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  cursor: pointer;

  &:hover { text-decoration: underline; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; border-radius: 4px; }
}

.play-all-btn:disabled { opacity: 0.45; box-shadow: none; cursor: default; }
</style>
