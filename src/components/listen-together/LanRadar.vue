<script setup lang="ts">
/** 局域网扫描的雷达示意：同心波纹从中心扩散，扫描停止时波纹静止 */
withDefaults(defineProps<{ active?: boolean; size?: number; icon?: string }>(), {
  active: true,
  size: 96,
  icon: 'wifi_tethering',
})
</script>

<template>
  <div class="lan-radar" :class="{ active }" :style="{ '--radar-size': `${size}px` }" aria-hidden="true">
    <span v-for="ring in 3" :key="ring" class="lan-radar-ring" :style="{ '--ring-index': ring - 1 }" />
    <span class="lan-radar-sweep" />
    <span class="lan-radar-core">
      <span class="material-symbols-rounded">{{ icon }}</span>
    </span>
  </div>
</template>

<style scoped lang="scss">
.lan-radar {
  position: relative;
  width: var(--radar-size);
  height: var(--radar-size);
  display: grid;
  place-items: center;
  flex-shrink: 0;
}

.lan-radar-ring {
  position: absolute;
  inset: 0;
  border-radius: 50%;
  border: 1.5px solid color-mix(in srgb, var(--md-primary) 55%, transparent);
  opacity: 0;
  transform: scale(0.42);

  .active & {
    animation: lan-radar-pulse 2.7s var(--ease-emphasized-decel) infinite;
    animation-delay: calc(var(--ring-index) * 0.9s);
  }
}

.lan-radar-sweep {
  position: absolute;
  inset: 8%;
  border-radius: 50%;
  background: conic-gradient(from 0deg,
    color-mix(in srgb, var(--md-primary) 26%, transparent) 0deg,
    transparent 70deg,
    transparent 360deg);
  opacity: 0;
  transition: opacity var(--duration-medium) var(--ease-standard);

  .active & {
    opacity: 1;
    animation: lan-radar-sweep 3.2s linear infinite;
  }
}

.lan-radar-core {
  position: relative;
  width: 46%;
  height: 46%;
  border-radius: 50%;
  display: grid;
  place-items: center;
  background: var(--md-primary-container);
  color: var(--md-on-primary-container);
  box-shadow: 0 0 0 6px color-mix(in srgb, var(--md-primary-container) 40%, transparent);
  transition: transform var(--duration-medium) var(--ease-emphasized-decel);

  .material-symbols-rounded { font-size: calc(var(--radar-size) * 0.22); }
  .active & { animation: lan-radar-breathe 2.7s var(--ease-standard) infinite; }
}

@keyframes lan-radar-pulse {
  0% { opacity: 0.85; transform: scale(0.42); }
  100% { opacity: 0; transform: scale(1); }
}

@keyframes lan-radar-sweep {
  to { transform: rotate(360deg); }
}

@keyframes lan-radar-breathe {
  0%, 100% { transform: scale(1); }
  50% { transform: scale(1.06); }
}

@media (prefers-reduced-motion: reduce) {
  .lan-radar-ring,
  .lan-radar-sweep,
  .lan-radar-core { animation: none !important; }
  .active .lan-radar-ring:first-child { opacity: 0.5; transform: scale(0.8); }
}
</style>
