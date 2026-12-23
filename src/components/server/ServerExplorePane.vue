<script setup lang="ts">
// 探索页「音乐服务器」标签：没有关键词时逛最近添加、最近播放、常听和随机歌曲，有关键词时跨服务器搜索
import { computed, onActivated, onBeforeUnmount, onDeactivated, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'
import { useI18n } from 'vue-i18n'
import { serverPageSize } from '@/modules/server/browseCache'
import { serverErrorMessageKey } from '@/modules/server/errors'
import { SERVER_DISCOVERIES, SERVER_SEARCH_KINDS, type ServerDiscovery, type ServerSearchKind } from '@/modules/server/types'
import { usePlayerStore } from '@/stores/player'
import { useServerStore } from '@/stores/server'
import { albumCard, artistCard } from './serverCards'
import ServerCardGrid from './ServerCardGrid.vue'
import ServerSongList from './ServerSongList.vue'
import { useServerExplore, type ServerExploreSection } from './useServerExplore'

const props = defineProps<{ query: string }>()

const { t } = useI18n()
const player = usePlayerStore()
const servers = useServerStore()

const { exploreProfileId: selectedId, exploreKind: kind, exploreDiscovery: discovery } = storeToRefs(servers)
const shown = ref(true)
onActivated(() => { shown.value = true })
onDeactivated(() => { shown.value = false })

const search = computed(() => props.query.trim())
const { visibleSections, listKey, refreshAll, refresh, loadMore, retry } = useServerExplore(() => ({
  query: search.value,
  kind: kind.value,
  discovery: discovery.value,
  profiles: servers.enabledProfiles,
  selectedId: selectedId.value,
  active: shown.value,
}))

const KIND_ICONS: Record<ServerSearchKind, string> = { songs: 'music_note', albums: 'album', artists: 'person' }
const DISCOVERY_ICONS: Record<ServerDiscovery, string> = {
  newest: 'new_releases', recent: 'history', frequent: 'trending_up', random: 'shuffle',
}
const isRandom = computed(() => !search.value && discovery.value === 'random')
const usesHistory = computed(() => !search.value && (discovery.value === 'recent' || discovery.value === 'frequent'))
const busy = computed(() => visibleSections.value.some(section => section.loading))
// 同屏有好几台服务器时，自动翻页会把后面的越推越远，改成手动加载
const autoLoad = computed(() => visibleSections.value.length === 1)

const hasContent = (section: ServerExploreSection) => serverPageSize(section.page) > 0
const cardsOf = (section: ServerExploreSection) => [
  ...section.page.albums.map(album => albumCard(album, t)),
  ...section.page.artists.map(artist => artistCard(artist, t)),
]

const sentinel = ref<HTMLElement[]>([])
let observer: IntersectionObserver | null = null
watch([() => sentinel.value[0] ?? null, busy], ([element]) => {
  observer?.disconnect()
  observer = null
  const section = visibleSections.value[0]
  // 失败后等用户点重试，不能停在底部时反复请求
  if (!element || !section || section.loading || section.error) return
  observer = new IntersectionObserver((entries) => {
    if (entries.some(entry => entry.isIntersecting)) loadMore(section.profile.id)
  }, { rootMargin: '600px 0px' })
  observer.observe(element)
}, { flush: 'post' })
onBeforeUnmount(() => observer?.disconnect())
</script>

<template>
  <div class="server-explore">
    <div class="server-bar">
      <template v-if="search">
        <button
          v-for="item in SERVER_SEARCH_KINDS"
          :key="item"
          type="button"
          class="server-chip"
          :class="{ active: kind === item }"
          :aria-pressed="kind === item"
          @click="kind = item"
        >
          <span class="material-symbols-rounded">{{ KIND_ICONS[item] }}</span><span>{{ t(`server.tab_${item}`) }}</span>
        </button>
      </template>
      <template v-else>
        <button
          v-for="item in SERVER_DISCOVERIES"
          :key="item"
          type="button"
          class="server-chip"
          :class="{ active: discovery === item }"
          :aria-pressed="discovery === item"
          @click="discovery = item"
        >
          <span class="material-symbols-rounded">{{ DISCOVERY_ICONS[item] }}</span><span>{{ t(`server.explore_${item}`) }}</span>
        </button>
      </template>
      <span class="server-bar-spacer" />
      <button
        type="button"
        class="server-icon-btn"
        :disabled="busy"
        :title="t('server.refresh')"
        :aria-label="t('server.refresh')"
        @click="refreshAll"
      >
        <span class="material-symbols-rounded" :class="{ 'server-spin': busy }">{{ busy ? 'progress_activity' : 'refresh' }}</span>
      </button>
    </div>

    <div v-if="servers.enabledProfiles.length > 1" class="server-bar" role="group" :aria-label="t('server.explore_filter')">
      <button type="button" class="server-chip" :class="{ active: !selectedId }" :aria-pressed="!selectedId" @click="selectedId = null">
        <span class="material-symbols-rounded">select_all</span><span>{{ t('server.explore_all') }}</span>
      </button>
      <button
        v-for="profile in servers.enabledProfiles"
        :key="profile.id"
        type="button"
        class="server-chip"
        :class="{ active: selectedId === profile.id }"
        :aria-pressed="selectedId === profile.id"
        @click="selectedId = profile.id"
      >
        <span class="material-symbols-rounded">dns</span><span>{{ profile.label }}</span>
      </button>
    </div>

    <p v-if="usesHistory" class="server-notice">{{ t('server.explore_history_note') }}</p>

    <section v-for="section in visibleSections" :key="section.profile.id" class="server-section">
      <h2 v-if="servers.enabledProfiles.length > 1" class="server-section-title">{{ section.profile.label }}</h2>

      <div v-if="section.error && !section.more" class="server-notice failed" role="status">
        <span class="material-symbols-rounded">error</span>
        <span>{{ t(serverErrorMessageKey(section.error)) }}</span>
        <button type="button" class="server-pill-btn" @click="retry(section.profile.id)">{{ t('player.retry') }}</button>
      </div>

      <template v-if="hasContent(section)">
        <div v-if="isRandom" class="server-bar">
          <button type="button" class="server-pill-btn primary" @click="player.playAll(section.page.songs)">
            <span class="material-symbols-rounded filled">play_arrow</span>{{ t('player.play_all') }}
          </button>
          <button type="button" class="server-pill-btn" :disabled="section.loading" @click="refresh(section.profile.id)">
            <span class="material-symbols-rounded">autorenew</span>{{ t('server.explore_shuffle') }}
          </button>
          <span class="server-random-desc">{{ t('server.explore_random_desc', { count: section.page.songs.length }, section.page.songs.length) }}</span>
        </div>
        <ServerSongList v-if="section.page.songs.length" :tracks="section.page.songs" :reset-key="listKey" />
        <ServerCardGrid v-else :cards="cardsOf(section)" :reset-key="listKey" />
      </template>
      <div v-else-if="section.loading" class="server-state">
        <span class="material-symbols-rounded server-spin">progress_activity</span>
      </div>
      <div v-else-if="section.loaded && !section.error" class="server-state">
        <span class="material-symbols-rounded">{{ search ? 'search_off' : 'library_music' }}</span>
        <p class="server-state-title">{{ t(search ? 'player.no_results' : 'server.empty') }}</p>
      </div>

      <div v-if="section.error && section.more" class="server-notice failed" role="status">
        <span class="material-symbols-rounded">error</span>
        <span>{{ t(serverErrorMessageKey(section.error)) }}</span>
        <button type="button" class="server-pill-btn" @click="retry(section.profile.id)">{{ t('player.retry') }}</button>
      </div>
      <div v-else-if="section.page.hasMore && autoLoad" ref="sentinel" class="server-more">
        <span v-if="section.loading && section.more" class="material-symbols-rounded server-spin">progress_activity</span>
      </div>
      <div v-else-if="section.page.hasMore" class="server-more">
        <button type="button" class="server-pill-btn" :disabled="section.loading" @click="loadMore(section.profile.id)">{{ t('home.more') }}</button>
      </div>
    </section>
  </div>
</template>

<style scoped lang="scss">
@use './serverPane.scss' as pane;

@include pane.controls;
@include pane.states;

.server-section + .server-section { margin-top: 28px; }

.server-section-title {
  margin: 0 0 12px;
  font-size: calc(17px * var(--text-scale));
  font-weight: 700;
}

.server-random-desc { font-size: var(--fs-12); color: var(--md-on-surface-variant); }

.server-more {
  display: flex;
  justify-content: center;
  min-height: 40px;
  padding: 12px 0;
  color: var(--md-on-surface-variant);
}
</style>
