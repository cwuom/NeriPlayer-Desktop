<script setup lang="ts">
// 播放 / 暂停图标：三角形从中间裂开变成两条竖线，再合回去。圆角由描边给出，变形途中也是圆的
import { onBeforeUnmount, ref, watch } from 'vue'

const props = defineProps<{ playing: boolean }>()

type Shape = readonly number[]
/** 左右两块，各四个角的 x、y */
const PLAY: Shape = [8.2, 5.9, 13.2, 9, 13.2, 15, 8.2, 18.1, 13.2, 9, 18, 12, 18, 12, 13.2, 15]
const PAUSE: Shape = [7.2, 6, 9.6, 6, 9.6, 18, 7.2, 18, 14.4, 6, 16.8, 6, 16.8, 18, 14.4, 18]
const DURATION = 240

const shape = ref<Shape>(props.playing ? PAUSE : PLAY)
let frame = 0

const pointsOf = (offset: number) => shape.value.slice(offset, offset + 8).join(' ')
/** 快要到位时稍稍冲过头再回来 */
const ease = (t: number) => 1 + 2.1 * (t - 1) ** 3 + 1.1 * (t - 1) ** 2

function morph(to: Shape) {
  cancelAnimationFrame(frame)
  if (document.hidden || window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
    shape.value = to
    return
  }
  const from = shape.value
  const started = performance.now()
  const step = (now: number) => {
    const progress = Math.min(1, Math.max(0, now - started) / DURATION)
    const eased = ease(progress)
    shape.value = progress < 1 ? from.map((value, index) => value + (to[index] - value) * eased) : to
    if (progress < 1) frame = requestAnimationFrame(step)
  }
  frame = requestAnimationFrame(step)
}

watch(() => props.playing, playing => morph(playing ? PAUSE : PLAY))
onBeforeUnmount(() => cancelAnimationFrame(frame))
</script>

<template>
  <svg class="play-pause-glyph" viewBox="0 0 24 24" aria-hidden="true">
    <polygon :points="pointsOf(0)" />
    <polygon :points="pointsOf(8)" />
  </svg>
</template>

<style scoped>
.play-pause-glyph {
  display: block;
  width: 1em;
  height: 1em;
  fill: currentcolor;
  stroke: currentcolor;
  stroke-width: 2;
  stroke-linejoin: round;
}
</style>
