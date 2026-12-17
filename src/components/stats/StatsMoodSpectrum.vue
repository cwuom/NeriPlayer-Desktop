<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, useId, watch } from 'vue'
import type { MoodListening } from '@/modules/insight/moodListening'
import {
  bandAt,
  spectrumBands,
  spectrumColorAt,
  spectrumHeightAt,
  spectrumPath,
} from '@/modules/insight/moodSpectrum'
import type { MusicMood } from '@/modules/insight/musicMood'
import { cancelFrame, scheduleFrame } from '@/utils/frameLoop'

// 整个时段的情绪起伏（对齐 Android MoodSpectrum）：点一段等于选中那种情绪；键盘操作走下方的情绪标签
const props = defineProps<{
  moods: ReadonlyArray<MoodListening<unknown>>
  limit: number
  selected: MusicMood | null
  label: string
}>()

const emit = defineEmits<{ select: [mood: MusicMood] }>()

const HEIGHT = 56
const HEIGHT_POINTS = 240
const COLOR_STOPS = 96
const MORPH_MS = 420

const gradientId = `mood-spectrum-${useId()}`
const rootRef = ref<HTMLElement | null>(null)
const width = ref(0)

const bands = computed(() => spectrumBands(props.moods, props.limit))
const targetHeights = computed(() =>
  Array.from({ length: HEIGHT_POINTS + 1 }, (_, index) => spectrumHeightAt(bands.value, index / HEIGHT_POINTS)))
const stops = computed(() => Array.from({ length: COLOR_STOPS + 1 }, (_, index) => ({
  offset: index / COLOR_STOPS,
  color: spectrumColorAt(bands.value, index / COLOR_STOPS, props.selected),
})))

// 切换时间范围时轮廓逐点过渡；颜色由 CSS 过渡
const heights = shallowRef(targetHeights.value)
let frame = 0

watch(targetHeights, (target) => {
  cancelFrame(frame)
  if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
    heights.value = target
    return
  }
  const from = heights.value
  const startedAt = performance.now()
  const step = (now: number) => {
    const progress = Math.min(1, Math.max(0, (now - startedAt) / MORPH_MS))
    const eased = 1 - (1 - progress) ** 3
    heights.value = target.map((value, index) => from[index] + (value - from[index]) * eased)
    if (progress < 1) frame = scheduleFrame(step)
  }
  frame = scheduleFrame(step)
})

const path = computed(() => (width.value > 0 ? spectrumPath(heights.value, width.value, HEIGHT) : ''))

function onClick(event: MouseEvent) {
  const mood = bandAt(bands.value, event.offsetX / Math.max(1, width.value))?.mood
  if (mood) emit('select', mood)
}

let observer: ResizeObserver | null = null
onMounted(() => {
  if (!rootRef.value) return
  width.value = rootRef.value.clientWidth
  observer = new ResizeObserver(([entry]) => { width.value = entry.contentRect.width })
  observer.observe(rootRef.value)
})
onUnmounted(() => {
  cancelFrame(frame)
  observer?.disconnect()
})
</script>

<template>
  <div ref="rootRef" class="mood-spectrum" role="img" :aria-label="label" @click="onClick">
    <svg :width="width" :height="HEIGHT" aria-hidden="true">
      <defs>
        <linearGradient :id="gradientId">
          <stop v-for="stop in stops" :key="stop.offset" :offset="stop.offset" :style="{ stopColor: stop.color }" />
        </linearGradient>
      </defs>
      <path :d="path" :fill="`url(#${gradientId})`" />
    </svg>
  </div>
</template>

<style scoped lang="scss">
.mood-spectrum {
  height: 56px;
  cursor: pointer;

  // 点击坐标始终相对容器
  svg { display: block; pointer-events: none; }
}

stop { transition: stop-color var(--duration-medium, 280ms) var(--ease-standard); }

@media (prefers-reduced-motion: reduce) {
  stop { transition: none; }
}
</style>
