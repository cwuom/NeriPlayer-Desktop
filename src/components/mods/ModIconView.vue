<script setup lang="ts">
// 模组给的矢量图标，24×24 画布。没写颜色的图层跟随文字颜色
import { computed, shallowRef, watch } from 'vue'
import { modColorToCss } from '@/modules/mods/look/colors'
import { glyphName, loadGlyphs } from '@/modules/mods/page/glyphs'
import type { ModIcon } from '@/modules/mods/types'

const props = withDefaults(defineProps<{ icon: ModIcon, selected?: boolean, size?: number }>(), {
  selected: false,
  size: 24,
})

/** 写的是应用自带图标的名字时要先去查，查不到就画拼图 */
const drawn = shallowRef<ModIcon>({ layers: [] })
watch(() => props.icon, async icon => {
  const name = glyphName(icon)
  if (!name) { drawn.value = icon; return }
  const find = await loadGlyphs()
  if (props.icon === icon) drawn.value = find(name) ?? find('Extension') ?? { layers: [] }
}, { immediate: true })

const layers = computed(() => (props.selected && drawn.value.selected || drawn.value.layers).map(layer => {
  const color = (layer.color && modColorToCss(layer.color)) || 'currentColor'
  return {
    d: layer.path,
    fill: layer.stroke == null ? color : 'none',
    stroke: layer.stroke == null ? 'none' : color,
    strokeWidth: layer.stroke ?? undefined,
    opacity: layer.alpha,
    fillRule: layer.evenOdd ? 'evenodd' as const : 'nonzero' as const,
    transform: `translate(${layer.x} ${layer.y}) rotate(${layer.rotate}) scale(${layer.scale})`,
  }
}))
</script>

<template>
  <svg class="mod-icon" viewBox="0 0 24 24" :width="size" :height="size" aria-hidden="true">
    <path
      v-for="(layer, index) in layers"
      :key="index"
      :d="layer.d"
      :fill="layer.fill"
      :stroke="layer.stroke"
      :stroke-width="layer.strokeWidth"
      :opacity="layer.opacity"
      :fill-rule="layer.fillRule"
      :transform="layer.transform"
      stroke-linecap="round"
      stroke-linejoin="round"
    />
  </svg>
</template>

<style scoped>
.mod-icon {
  display: block;
  flex: none;
}
</style>
