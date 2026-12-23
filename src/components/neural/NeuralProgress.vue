<script setup lang="ts">
// 细进度条；负数表示还不知道进度
const props = defineProps<{ value: number }>()
</script>

<template>
  <div
    class="neural-progress"
    :class="{ unknown: props.value < 0 }"
    role="progressbar"
    aria-valuemin="0"
    aria-valuemax="100"
    :aria-valuenow="props.value < 0 ? undefined : Math.round(props.value * 100)"
  >
    <span :style="props.value < 0 ? undefined : { transform: `scaleX(${Math.min(1, props.value)})` }"></span>
  </div>
</template>

<style scoped lang="scss">
.neural-progress {
  overflow: hidden;
  height: 4px;
  border-radius: var(--radius-full);
  background: var(--neural-fill, var(--md-surface-container-high));

  span {
    display: block;
    width: 100%;
    height: 100%;
    border-radius: inherit;
    background: var(--neural-accent, var(--md-primary));
    transform-origin: left;
    transition: transform 0.2s linear;
  }

  &.unknown span {
    width: 35%;
    transition: none;
    animation: neural-progress-slide 1.4s ease-in-out infinite;
  }
}

@keyframes neural-progress-slide {
  from { transform: translateX(-100%); }
  to { transform: translateX(290%); }
}

@media (prefers-reduced-motion: reduce) {
  .neural-progress.unknown span { width: 100%; opacity: 0.5; animation: none; }
}
</style>
