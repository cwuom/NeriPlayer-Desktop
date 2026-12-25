<script setup lang="ts">
// 模组的图标。没有写图标时用名字的第一个字，颜色由标识算出来，同一个模组永远是同一种颜色
import { computed } from 'vue'
import ModIconView from '@/components/mods/ModIconView.vue'
import { manifestIcon, modHue, modInitial } from '@/modules/mods/manage/looks'
import type { ModIcon, ModManifest } from '@/modules/mods/types'

const props = withDefaults(defineProps<{ manifest: ModManifest, icon?: ModIcon | null, size?: number }>(), { icon: null, size: 40 })

const art = computed(() => props.icon ?? manifestIcon(props.manifest.icon))
const style = computed(() => ({
  '--mod-hue': String(Math.round(modHue(props.manifest))),
  width: `${props.size}px`,
  height: `${props.size}px`,
  fontSize: `${Math.round(props.size * 0.44)}px`,
}))
</script>

<template>
  <span class="mod-avatar" :style="style" aria-hidden="true">
    <ModIconView v-if="art" :icon="art" :size="Math.round(size * 0.58)" />
    <template v-else>{{ modInitial(manifest.name) }}</template>
  </span>
</template>

<style scoped lang="scss">
.mod-avatar {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  border-radius: 28%;
  background: hsl(var(--mod-hue), 52%, 86%);
  color: hsl(var(--mod-hue), 58%, 28%);
  font-weight: 600;
  line-height: 1;
  user-select: none;
}

:global(.dark-theme .mod-avatar) {
  background: hsl(var(--mod-hue), 36%, 27%);
  color: hsl(var(--mod-hue), 60%, 84%);
}
</style>
