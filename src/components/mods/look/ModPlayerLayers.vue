<script setup lang="ts">
// 播放页上的模组动效，place 决定在内容的上面还是下面
import type { OwnedEffect } from '@/modules/mods/look/appearance'
import { LAYER_PIXELS, layerPatience, type ModScene } from './modVisuals'
import ModShaderCanvas from './ModShaderCanvas.vue'

defineProps<{ place: string, layers: readonly OwnedEffect[], scene: ModScene }>()
</script>

<template>
  <div class="mod-layers" aria-hidden="true">
    <template v-for="(layer, index) in layers" :key="layer.key">
      <ModShaderCanvas
        v-if="layer.effect.slot === place"
        :effect="layer"
        :scene="scene"
        :patience="layerPatience(index)"
        :pixels="LAYER_PIXELS"
      />
    </template>
  </div>
</template>

<style scoped>
.mod-layers {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  height: 100%;
  overflow: hidden;
  pointer-events: none;
}
</style>
