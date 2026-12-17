<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import type { TrackMood } from '@/modules/insight/musicMood'
import MoodGlyph from './MoodGlyph.vue'

// 排行列表里一首歌的情绪与曲风（对齐 Android StatTrackMoodLine）；列宽不够时先收起标签，再收起次要情绪
defineProps<{ mood: TrackMood }>()

const { t } = useI18n()
</script>

<template>
  <span class="track-moods">
    <span v-for="share in mood.moods.slice(0, 3)" :key="share.mood" class="track-mood">
      <MoodGlyph :mood="share.mood" />
      {{ t(`mood.${share.mood}`) }}
    </span>
    <span v-if="mood.tags.length" class="track-tag">{{ mood.tags[0] }}</span>
  </span>
</template>

<style scoped lang="scss">
.track-moods {
  display: inline-flex;
  flex: 0 0 auto;
  align-items: center;
  gap: 8px;
  font-size: var(--fs-11);
  color: var(--md-on-surface-variant);
  white-space: nowrap;
  animation: track-moods-in 200ms var(--ease-standard);
}

.track-mood {
  display: inline-flex;
  align-items: center;
  gap: 4px;

  &:nth-child(n + 2) { display: none; }
}

.track-tag { display: none; }

@container (min-width: 640px) {
  .track-mood:nth-child(n + 2) { display: inline-flex; }
}

@container (min-width: 820px) {
  .track-tag { display: inline; }
}

@keyframes track-moods-in { from { opacity: 0; } }

@media (prefers-reduced-motion: reduce) {
  .track-moods { animation: none; }
}
</style>
