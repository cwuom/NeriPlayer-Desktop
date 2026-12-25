<script setup lang="ts">
// 跟在歌名后面的小标签，文字由模组定，颜色跟着主题走
import { toneColor } from '@/modules/mods/source/playable'
import type { ModBadge } from '@/types/track'

defineProps<{ badges: readonly ModBadge[] }>()
</script>

<template>
  <span v-for="badge in badges" :key="`${badge.text}|${badge.tone}`" class="mod-badge" :style="{ color: toneColor(badge.tone) }">{{ badge.text }}</span>
</template>

<style scoped lang="scss">
.mod-badge {
  position: relative;
  display: inline-block;
  flex-shrink: 0;
  max-width: 96px;
  margin-left: 6px;
  padding: 0 5px;
  overflow: hidden;
  border-radius: 5px;
  font-size: var(--fs-11);
  font-weight: 500;
  line-height: 1.5;
  text-overflow: ellipsis;
  white-space: nowrap;
  vertical-align: middle;

  &::before {
    position: absolute;
    inset: 0;
    background: currentColor;
    content: '';
    opacity: 0.14;
  }
}
</style>
