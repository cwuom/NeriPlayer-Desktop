<script setup lang="ts">
// 封面或者图标，占满外面给的大小。图片取不到时露出后面的图标
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import ModIconView from '@/components/mods/ModIconView.vue'
import type { ModIcon } from '@/modules/mods/types'

withDefaults(defineProps<{ src: string | null, icon?: ModIcon | null, alt?: string, iconSize?: number }>(), { icon: null, alt: '', iconSize: 24 })
</script>

<template>
  <span class="page-picture">
    <BilibiliCoverImage v-if="src" :src="src" :alt="alt" loading="lazy" decoding="async">
      <span class="material-symbols-rounded" aria-hidden="true">image</span>
    </BilibiliCoverImage>
    <ModIconView v-else-if="icon" :icon="icon" :size="iconSize" />
    <span v-else class="material-symbols-rounded" aria-hidden="true">music_note</span>
  </span>
</template>

<style scoped>
.page-picture {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  overflow: hidden;
  border-radius: inherit;
  background: color-mix(in srgb, var(--md-on-surface) 7%, transparent);
  color: var(--page-ink-soft, var(--md-on-surface-variant));
}

.page-picture :deep(img) { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
</style>
