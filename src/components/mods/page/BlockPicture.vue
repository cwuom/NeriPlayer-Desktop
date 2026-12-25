<script setup lang="ts">
// 单独的一张图片或者一个图标
import { computed } from 'vue'
import ModIconView from '@/components/mods/ModIconView.vue'
import { boxCss, colorCss, inkVariables } from '@/modules/mods/page/css'
import type { IconBlock, ImageBlock } from '@/modules/mods/page/model'
import PagePictureView from './PagePictureView.vue'
import { usePageScene } from './scene'

const props = defineProps<{ block: ImageBlock | IconBlock }>()
const { page } = usePageScene()

const box = computed(() => {
  const { block } = props
  const style = { ...boxCss(block.box, block.type === 'icon'), ...inkVariables(block.box) }
  // 旧的 WebKit 不认识宽高比，图片另外用内边距撑开
  if (block.type === 'image') delete style.aspectRatio
  if (block.type === 'icon' && block.color) style.color = colorCss(block.color)
  return style
})
/** 写了高度时按写的来，不用再撑开 */
const spread = computed(() => {
  const { block } = props
  return block.type === 'image' && !block.box.height ? `${100 / (block.box.ratio ?? block.ratio)}%` : undefined
})
const label = computed(() => (props.block.type === 'image' ? props.block.caption : props.block.title))
</script>

<template>
  <figure class="page-figure" :class="block.type">
    <component
      :is="block.action ? 'button' : 'div'"
      class="box"
      :class="{ rounded: block.type === 'image' && !block.box.corners.length }"
      :type="block.action ? 'button' : undefined"
      :aria-label="block.action || block.type === 'icon' ? label || undefined : undefined"
      :role="!block.action && block.type === 'icon' && label ? 'img' : undefined"
      :style="box"
      @click="block.action && page.act(block.action)"
    >
      <template v-if="block.type === 'image'">
        <span v-if="spread" class="spread" :style="{ paddingTop: spread }" />
        <PagePictureView :src="block.url" :alt="block.caption" />
      </template>
      <ModIconView v-else-if="block.icon" :icon="block.icon" :size="block.size" />
    </component>
    <figcaption v-if="block.type === 'image' && block.caption" class="caption">{{ block.caption }}</figcaption>
  </figure>
</template>

<style scoped lang="scss">
.page-figure { margin: 0; min-width: 0; }
.icon { display: flex; }

.box {
  position: relative;
  display: block;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
}

.image .box { width: 100%; }
.icon .box { display: flex; align-items: center; justify-content: center; }
.rounded { border-radius: var(--radius-lg); overflow: hidden; }
button.box { cursor: pointer; }
button.box:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
.spread { display: block; }
.caption { margin-top: 6px; color: var(--page-ink-soft); font-size: var(--fs-12); overflow-wrap: anywhere; }
</style>
