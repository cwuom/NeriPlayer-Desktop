<script setup lang="ts">
import { computed } from 'vue'
import { moodColor, moodLift, type MusicMood } from '@/modules/insight/musicMood'

// 情绪的小图形（对齐 Android MoodGlyph）：五根音柱排出它在光谱上隆起的轮廓，不只靠颜色区分
const props = defineProps<{ mood: MusicMood }>()

const BARS = 5
const WIDTH = 15
const HEIGHT = 12
const BAR_WIDTH = WIDTH / (BARS * 2 - 1)

const path = computed(() => Array.from({ length: BARS }, (_, index) => {
  const half = (HEIGHT - BAR_WIDTH) / 2 * (0.15 + 0.85 * moodLift(props.mood, (index + 0.5) / BARS))
  const x = (BAR_WIDTH * (index * 2 + 0.5)).toFixed(2)
  return `M${x},${(HEIGHT / 2 - half).toFixed(2)}V${(HEIGHT / 2 + half).toFixed(2)}`
}).join(''))
</script>

<template>
  <svg class="mood-glyph" :viewBox="`0 0 ${WIDTH} ${HEIGHT}`" :width="WIDTH" :height="HEIGHT" aria-hidden="true">
    <path :d="path" :stroke-width="BAR_WIDTH" :style="{ stroke: moodColor(mood) }" />
  </svg>
</template>

<style scoped>
.mood-glyph { flex: 0 0 auto; }

path {
  fill: none;
  stroke-linecap: round;
}
</style>
