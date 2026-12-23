<script setup lang="ts">
// 服务器歌手：只列专辑，歌曲从专辑里看
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRoute, useRouter } from 'vue-router'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import ServerCardGrid from '@/components/server/ServerCardGrid.vue'
import ServerDetailState from '@/components/server/ServerDetailState.vue'
import { albumCard } from '@/components/server/serverCards'
import { useServerDetail } from '@/components/server/useServerDetail'
import { filterAndRank, searchValue } from '@/modules/search/textMatcher'

defineOptions({ name: 'ServerArtistView' })

const { t } = useI18n()
const route = useRoute()
const router = useRouter()

const { page, title, coverUrl, ready, loading, error, load } = useServerDetail('artist', page => page.artists[0])

const search = ref('')
const albums = computed(() => page.value.albums)
const cards = computed(() => filterAndRank(search.value, albums.value, album => [searchValue(album.name)])
  .map(album => albumCard(album, t)))
</script>

<template>
  <div class="detail-view">
    <header class="detail-header" data-tauri-drag-region>
      <button type="button" class="back-btn" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
      <div v-if="albums.length" class="header-search">
        <span class="material-symbols-rounded search-icon">search</span>
        <input
          v-model="search"
          class="search-input"
          :placeholder="t('server.search_artist_albums_hint')"
          :aria-label="t('server.search_artist_albums_hint')"
        />
      </div>
    </header>

    <section class="detail-hero">
      <div class="hero-cover server-artist-cover">
        <BilibiliCoverImage v-if="coverUrl" :src="coverUrl">
          <span class="material-symbols-rounded filled server-hero-icon">person</span>
        </BilibiliCoverImage>
        <span v-else class="material-symbols-rounded filled server-hero-icon">person</span>
      </div>
      <div class="hero-info">
        <h1 class="hero-title">{{ title }}</h1>
        <p v-if="albums.length" class="hero-meta">{{ t('server.album_count', { count: albums.length }, albums.length) }}</p>
        <div class="hero-actions">
          <button type="button" class="hero-icon-btn" :disabled="loading" :title="t('server.refresh')" :aria-label="t('server.refresh')" @click="load(true)">
            <span class="material-symbols-rounded" :class="{ spinning: loading }">{{ loading ? 'progress_activity' : 'refresh' }}</span>
          </button>
        </div>
      </div>
    </section>

    <ServerDetailState :ready="ready" :empty="!albums.length" :error="error" :empty-text="t('server.empty')" @retry="load(true)" />
    <template v-if="albums.length">
      <div v-if="!cards.length" class="state-center"><p>{{ t('player.no_results') }}</p></div>
      <ServerCardGrid v-else :cards="cards" :reset-key="`${String(route.params.id)}:${search}`" />
    </template>
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.server-artist-cover { border-radius: 50%; }
.server-cards { margin-top: 20px; }
.server-hero-icon { font-size: 48px; opacity: 0.3; }
</style>
