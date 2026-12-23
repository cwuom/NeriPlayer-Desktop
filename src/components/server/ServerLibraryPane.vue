<script setup lang="ts">
// 音乐库「音乐服务器」标签：专辑、歌曲、歌手、歌单和喜欢，多台服务器时在这里切换
import { computed, onActivated, onDeactivated, ref, useTemplateRef } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import { SERVER_CATEGORIES, type ServerCategory } from '@/modules/server/browseCache'
import { serverErrorMessageKey } from '@/modules/server/errors'
import { SERVER_SETTINGS_ROUTE } from '@/modules/server/routes'
import { usePlayerStore } from '@/stores/player'
import { useServerStore } from '@/stores/server'
import { albumCard, artistCard } from './serverCards'
import ServerCardGrid from './ServerCardGrid.vue'
import ServerSongList from './ServerSongList.vue'
import { useServerCatalog } from './useServerCatalog'

const props = defineProps<{ searchQuery: string }>()

const { t } = useI18n()
const router = useRouter()
const player = usePlayerStore()
const servers = useServerStore()
void servers.ensureLoaded()

// 音乐库页面有 KeepAlive：离开后不再拉取，回来时按新鲜度补上
const shown = ref(true)
onActivated(() => { shown.value = true })
onDeactivated(() => { shown.value = false })

const { listKey, query, albums, artists, songs, artwork, isEmpty, loading, error, load } = useServerCatalog(
  () => props.searchQuery, () => shown.value,
)

const CATEGORY_ICONS: Record<ServerCategory, string> = {
  albums: 'album', songs: 'music_note', artists: 'person', playlists: 'queue_music', favorites: 'favorite',
}
const isSongs = computed(() => servers.libraryCategory === 'songs' || servers.libraryCategory === 'favorites')
const cards = computed(() => servers.libraryCategory === 'artists'
  ? artists.value.map(artist => artistCard(artist, t, artwork.value))
  : albums.value.map(album => albumCard(album, t)))
const resultCount = computed(() => (isSongs.value ? songs.value.length : cards.value.length))
const songList = useTemplateRef<InstanceType<typeof ServerSongList>>('songList')
</script>

<template>
  <div class="server-library">
    <div v-if="!servers.hasServers" class="server-state">
      <template v-if="servers.loadError">
        <span class="material-symbols-rounded">error</span>
        <p class="server-state-title">{{ t(serverErrorMessageKey(servers.loadError)) }}</p>
        <button type="button" class="server-pill-btn" @click="servers.ensureLoaded()">{{ t('player.retry') }}</button>
      </template>
      <span v-else-if="!servers.loaded" class="material-symbols-rounded server-spin">progress_activity</span>
      <template v-else>
        <span class="material-symbols-rounded">dns</span>
        <p class="server-state-title">{{ t('server.none') }}</p>
        <p class="server-state-hint">{{ t('server.none_hint') }}</p>
        <button type="button" class="server-pill-btn primary" @click="router.push(SERVER_SETTINGS_ROUTE)">{{ t('server.add') }}</button>
      </template>
    </div>

    <template v-else>
      <div v-if="servers.enabledProfiles.length > 1" class="server-bar" role="group" :aria-label="t('server.title')">
        <button
          v-for="profile in servers.enabledProfiles"
          :key="profile.id"
          type="button"
          class="server-chip"
          :class="{ active: servers.libraryProfile?.id === profile.id }"
          :aria-pressed="servers.libraryProfile?.id === profile.id"
          @click="servers.pickedProfileId = profile.id"
        >
          <span class="material-symbols-rounded">dns</span><span>{{ profile.label }}</span>
        </button>
      </div>

      <div class="server-bar">
        <button
          v-for="category in SERVER_CATEGORIES"
          :key="category"
          type="button"
          class="server-chip"
          :class="{ active: servers.libraryCategory === category }"
          :aria-pressed="servers.libraryCategory === category"
          @click="servers.libraryCategory = category"
        >
          <span class="material-symbols-rounded">{{ CATEGORY_ICONS[category] }}</span><span>{{ t(`server.tab_${category}`) }}</span>
        </button>
        <span class="server-bar-spacer" />
        <button
          v-if="isSongs && songs.length"
          type="button"
          class="server-icon-btn"
          :title="t('common.multi_select')"
          :aria-label="t('common.multi_select')"
          @click="songList?.enterSelectionMode()"
        >
          <span class="material-symbols-rounded">checklist</span>
        </button>
        <button
          type="button"
          class="server-icon-btn"
          :disabled="loading"
          :title="t('server.refresh')"
          :aria-label="t('server.refresh')"
          @click="load(true)"
        >
          <span class="material-symbols-rounded" :class="{ 'server-spin': loading }">{{ loading ? 'progress_activity' : 'refresh' }}</span>
        </button>
      </div>

      <div v-if="error && !isEmpty" class="server-notice failed" role="status">
        <span class="material-symbols-rounded">error</span>
        <span>{{ t(serverErrorMessageKey(error)) }}</span>
        <button type="button" class="server-pill-btn" @click="load(true)">{{ t('player.retry') }}</button>
      </div>

      <div v-if="isEmpty && error" class="server-state">
        <span class="material-symbols-rounded">cloud_off</span>
        <p class="server-state-title">{{ t(serverErrorMessageKey(error)) }}</p>
        <button type="button" class="server-pill-btn" @click="load(true)">{{ t('player.retry') }}</button>
      </div>
      <div v-else-if="isEmpty && loading" class="server-state">
        <span class="material-symbols-rounded server-spin">progress_activity</span>
      </div>
      <div v-else-if="resultCount === 0" class="server-state">
        <span class="material-symbols-rounded">{{ query ? 'search_off' : CATEGORY_ICONS[servers.libraryCategory] }}</span>
        <p class="server-state-title">{{ t(query ? 'player.no_results' : 'server.empty') }}</p>
      </div>
      <template v-else-if="isSongs">
        <div class="server-bar">
          <button type="button" class="server-pill-btn primary" @click="player.playAll(songs)">
            <span class="material-symbols-rounded filled">play_arrow</span>{{ t('player.play_all') }}
          </button>
          <button type="button" class="server-pill-btn" @click="player.shufflePlay(songs)">
            <span class="material-symbols-rounded">shuffle</span>{{ t('player.shuffle_play') }}
          </button>
        </div>
        <ServerSongList ref="songList" :tracks="songs" :reset-key="listKey" />
      </template>
      <ServerCardGrid v-else :cards="cards" :reset-key="listKey" />
    </template>
  </div>
</template>

<style scoped lang="scss">
@use './serverPane.scss' as pane;

@include pane.controls;
@include pane.states;
</style>
