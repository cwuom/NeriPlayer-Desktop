<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { usePlaybackStatsStore, type TrackStat } from '@/stores/playbackStats'
import { buildHotPlaylist, isHotPlaylistPeriod, type HotPlaylistPeriod } from '@/modules/library/hotPlaylists'
import StatsTrackList from '@/components/stats/StatsTrackList.vue'
import TrackContextMenu from '@/components/TrackContextMenu.vue'
import { useStatTrackPlayback } from '@/components/stats/useStatTrackPlayback'
import { useStatsFormat } from '@/components/stats/useStatsFormat'

defineOptions({ name: 'HotPlaylistView' })

const route = useRoute()
const router = useRouter()
const { t } = useI18n()
const stats = usePlaybackStatsStore()
const format = useStatsFormat()
const { startingIdentity, isCurrent, resolveStatTrack, playResolved, playStatList } = useStatTrackPlayback()

const period = computed<HotPlaylistPeriod>(() => (isHotPlaylistPeriod(route.params.period) ? route.params.period : 'week'))
const hot = computed(() => buildHotPlaylist(stats.summaries[period.value], period.value))
const loaded = ref(false)

const trackMenuRef = ref<InstanceType<typeof TrackContextMenu> | null>(null)

async function openStatMenu(event: MouseEvent, item: TrackStat) {
  event.preventDefault()
  const { clientX, clientY } = event
  const track = await resolveStatTrack(item)
  if (track) trackMenuRef.value?.openAt(clientX, clientY, track)
}

async function load() {
  loaded.value = false
  await stats.flushAndRefresh()
  loaded.value = true
}

onMounted(load)
</script>

<template>
  <div class="detail-view hot-view">
    <header class="detail-header" data-tauri-drag-region>
      <button type="button" class="back-btn" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
    </header>

    <section class="detail-hero">
      <div class="hero-cover hot-cover" aria-hidden="true">
        <span class="material-symbols-rounded filled">bolt</span>
      </div>
      <div class="hero-info">
        <h1 class="hero-title">{{ t(`library.hot_playlist_${period}`) }}</h1>
        <p class="hero-meta">
          {{ t('library.hot_playlist_summary', { count: format.number(hot.tracks.length), plays: format.number(hot.totalPlayCount) }) }}
        </p>
        <p class="hero-desc">{{ t(`library.hot_rule_${period}`) }}</p>
        <div class="hero-actions">
          <button
            type="button"
            class="play-all-btn"
            :disabled="hot.tracks.length === 0 || !!startingIdentity"
            @click="playStatList(hot.tracks)"
          >
            <span class="material-symbols-rounded filled">play_arrow</span>
            {{ t('player.play_all') }}
          </button>
        </div>
      </div>
    </section>

    <div v-if="!loaded && hot.tracks.length === 0" class="state-center">
      <span class="material-symbols-rounded spinning">progress_activity</span>
    </div>
    <div v-else-if="hot.tracks.length === 0 && stats.loadError" class="hot-empty" role="alert">
      <p class="hot-empty-title">{{ t('player.load_failed') }}</p>
      <p class="hot-empty-hint">{{ stats.loadError }}</p>
      <button type="button" class="hot-retry-btn" @click="load">{{ t('player.retry') }}</button>
    </div>
    <div v-else-if="hot.tracks.length === 0" class="hot-empty">
      <p class="hot-empty-title">{{ t('library.hot_empty') }}</p>
      <p class="hot-empty-hint">{{ t('library.hot_empty_hint') }}</p>
    </div>
    <StatsTrackList
      v-else
      :items="hot.tracks"
      mode="play_count"
      :starting-key="startingIdentity"
      :is-current="isCurrent"
      @play="playStatList(hot.tracks, $event)"
      @menu="openStatMenu"
    />

    <TrackContextMenu ref="trackMenuRef" @play="playResolved" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.hot-cover {
  background: color-mix(in srgb, var(--md-primary) 14%, var(--md-surface-container-high));
  color: var(--md-primary);

  > .material-symbols-rounded { font-size: 72px; opacity: 1; }
}

.play-all-btn:disabled {
  opacity: 0.45;
  box-shadow: none;
  cursor: default;
}

.hot-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  padding: 64px 24px;
  text-align: center;
}

.hot-empty-title {
  margin: 0;
  font-size: var(--fs-15);
  font-weight: 600;
}

.hot-empty-hint {
  margin: 0;
  font-size: var(--fs-13);
  color: var(--md-on-surface-variant);
}

.hot-retry-btn {
  margin-top: 10px;
  padding: 8px 20px;
  border: none;
  border-radius: 999px;
  background: var(--md-secondary-container);
  color: var(--md-on-secondary-container);
  font: inherit;
  font-size: var(--fs-13);
  cursor: pointer;
}

.hot-retry-btn:focus-visible {
  outline: 2px solid var(--md-primary);
  outline-offset: 2px;
}
</style>
