<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import type { TrackStat } from '@/stores/playbackStats'
import { listedMoodCount, type MoodListening, type MoodListeningInsights } from '@/modules/insight/moodListening'
import { moodColor, type MusicMood } from '@/modules/insight/musicMood'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import MoodGlyph from './MoodGlyph.vue'
import StatsMoodSpectrum from './StatsMoodSpectrum.vue'
import { useStatsFormat } from './useStatsFormat'

// 一段时间里听了哪些情绪（对齐 Android PlaybackStatsMoodCard）：选中一种情绪会列出它听得最多的几首
const props = defineProps<{
  insights: MoodListeningInsights<TrackStat>
  totalTracks: number
  isCurrent: (item: TrackStat) => boolean
}>()

const emit = defineEmits<{
  play: [item: TrackStat]
  menu: [event: MouseEvent, item: TrackStat]
}>()

const MAX_TAGS = 16

const { t } = useI18n()
const format = useStatsFormat()

const chosen = ref<MusicMood | null>(null)
const listed = computed(() => listedMoodCount(props.insights.moods))
const shown = computed(() => props.insights.moods.slice(0, listed.value))
const selected = computed(() => shown.value.find(entry => entry.mood === chosen.value) ?? null)
const tags = computed(() => props.insights.tags.slice(0, MAX_TAGS))
const otherShare = computed(() => props.insights.moods.slice(listed.value).reduce((sum, entry) => sum + entry.share, 0))

// 收起时仍显示刚才那种情绪的歌，直到收起动画结束
const opened = shallowRef<MoodListening<TrackStat> | null>(null)
watch(selected, (entry) => { if (entry) opened.value = entry }, { immediate: true })

const spectrumLabel = computed(() => t('stats.mood_spectrum', {
  summary: shown.value.map(entry => `${t(`mood.${entry.mood}`)} ${format.percent(entry.share)}`).join(', '),
}))

function toggle(mood: MusicMood) {
  chosen.value = chosen.value === mood ? null : mood
}
</script>

<template>
  <section class="stats-card mood-card">
    <div class="card-head">
      <div>
        <h2 class="card-title">{{ t('stats.mood_title') }}</h2>
        <p class="card-subtitle">
          {{ t('stats.mood_coverage', { known: format.number(insights.analyzedTracks), total: format.number(totalTracks) }) }}
        </p>
      </div>
    </div>

    <template v-if="shown.length">
      <StatsMoodSpectrum
        :moods="insights.moods"
        :limit="listed"
        :selected="selected?.mood ?? null"
        :label="spectrumLabel"
        @select="toggle"
      />
      <TransitionGroup tag="div" name="mood-chip" class="chips">
        <button
          v-for="entry in shown"
          :key="entry.mood"
          type="button"
          class="mood-chip"
          :class="{ selected: entry === selected }"
          :style="{ '--mood-color': moodColor(entry.mood) }"
          :aria-pressed="entry === selected"
          @click="toggle(entry.mood)"
        >
          <MoodGlyph :mood="entry.mood" />
          <span>{{ t(`mood.${entry.mood}`) }}</span>
          <span class="chip-detail">{{ format.percent(entry.share) }}</span>
        </button>
        <span v-if="otherShare > 0" key="other" class="mood-chip other">
          <span>{{ t('stats.mood_other') }}</span>
          <span class="chip-detail">{{ format.percent(otherShare) }}</span>
        </span>
      </TransitionGroup>

      <div class="mood-tracks" :class="{ open: selected }" :inert="!selected">
        <div class="mood-tracks-clip">
          <ul
            v-if="opened"
            :key="opened.mood"
            class="track-rows"
            :aria-label="t('stats.mood_tracks', { mood: t(`mood.${opened.mood}`) })"
          >
            <li v-for="track in opened.tracks" :key="track.identityKey">
              <button
                type="button"
                class="track-row"
                :class="{ active: isCurrent(track) }"
                :aria-label="t('stats.play_track', { name: track.name || t('stats.unknown_track') })"
                @click="emit('play', track)"
                @contextmenu="emit('menu', $event, track)"
              >
                <span class="track-cover">
                  <BilibiliCoverImage v-if="track.coverUrl" :src="track.coverUrl" loading="lazy">
                    <span class="material-symbols-rounded filled">music_note</span>
                  </BilibiliCoverImage>
                  <span v-else class="material-symbols-rounded filled">music_note</span>
                </span>
                <span class="track-info">
                  <span class="track-title">{{ track.name || t('stats.unknown_track') }}</span>
                  <span class="track-artist">{{ track.artist }}</span>
                </span>
                <span class="track-duration">{{ format.duration(track.totalListenMs) }}</span>
              </button>
            </li>
          </ul>
        </div>
      </div>
    </template>

    <template v-if="tags.length">
      <h3 class="tags-title">{{ t('stats.mood_tags') }}</h3>
      <TransitionGroup tag="div" name="mood-chip" class="chips">
        <span v-for="entry in tags" :key="entry.tag" class="tag-chip">
          <span>{{ entry.tag }}</span>
          <span class="chip-detail">{{ format.number(entry.trackCount) }}</span>
        </span>
      </TransitionGroup>
    </template>
  </section>
</template>

<style scoped lang="scss">
@use './statsCard.scss' as card;

@include card.card;

.chips {
  position: relative;
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.mood-spectrum + .chips { margin-top: 14px; }

.mood-chip,
.tag-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 30px;
  padding: 4px 11px;
  border-radius: var(--radius-full);
  font-size: var(--fs-13);
  font-weight: 500;
}

.mood-chip {
  min-height: 34px;
  // 文字始终用内容色保证可读，情绪颜色只在图形与底色上
  background: color-mix(in srgb, var(--mood-color) 13%, transparent);
  color: var(--md-on-surface);
  transition: background var(--duration-short), box-shadow var(--duration-short);

  &:is(button):hover { background: color-mix(in srgb, var(--mood-color) 21%, transparent); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }

  &.selected {
    background: color-mix(in srgb, var(--mood-color) 30%, transparent);
    box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--mood-color) 60%, transparent);
  }
}

.tag-chip,
.mood-chip.other { background: color-mix(in srgb, var(--md-on-surface) 6%, transparent); }

.chip-detail {
  color: var(--md-on-surface-variant);
  font-variant-numeric: tabular-nums;
}

.tags-title {
  margin: 18px 0 10px;
  font-size: var(--fs-14);
  font-weight: 600;
}

.mood-tracks {
  display: grid;
  grid-template-rows: 0fr;
  opacity: 0;
  transition: grid-template-rows 300ms var(--ease-standard), opacity 200ms var(--ease-standard);

  &.open {
    grid-template-rows: 1fr;
    opacity: 1;
  }
}

.mood-tracks-clip {
  min-height: 0;
  margin: 0 -10px;
  overflow: hidden;
}

.track-rows {
  margin: 0;
  padding: 10px 0 0;
  list-style: none;
  animation: mood-fade-in 200ms var(--ease-standard);
}

.track-row {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  min-height: 52px;
  padding: 6px 10px;
  border-radius: var(--radius-md);
  text-align: left;
  transition: background var(--duration-short);

  &:hover { background: var(--state-hover); }
  &:active { background: var(--state-pressed); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
  &.active .track-title { color: var(--md-primary); }
}

.track-cover { @include card.artwork(36px); }

.track-info {
  display: flex;
  flex: 1 1 0;
  min-width: 0;
  flex-direction: column;
}

.track-title,
.track-artist {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.track-title {
  font-size: var(--fs-14);
  font-weight: 500;
  transition: color var(--duration-short);
}

.track-artist,
.track-duration {
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
}

.track-duration { font-variant-numeric: tabular-nums; }

.mood-chip-move { transition: transform 280ms var(--ease-standard); }

.mood-chip-enter-active,
.mood-chip-leave-active { transition: opacity 180ms var(--ease-standard); }

.mood-chip-leave-active { position: absolute; }

.mood-chip-enter-from,
.mood-chip-leave-to { opacity: 0; }

@keyframes mood-fade-in { from { opacity: 0; } }

@media (prefers-reduced-motion: reduce) {
  .mood-tracks,
  .mood-chip-move,
  .mood-chip-enter-active,
  .mood-chip-leave-active { transition: none; }

  .track-rows { animation: none; }
}
</style>
