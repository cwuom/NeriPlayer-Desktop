<script setup lang="ts">
// 一列内容块。相邻的控件和列表连成一张卡片，块和块之间留多少空由种类决定
import { computed, type Component } from 'vue'
import type { PageBlock, PageValue } from '@/modules/mods/page/model'
import { isPanel, pageSlots } from '@/modules/mods/page/slots'
import BlockChart from './BlockChart.vue'
import BlockChoice from './BlockChoice.vue'
import BlockControl from './BlockControl.vue'
import BlockCovers from './BlockCovers.vue'
import BlockHeading from './BlockHeading.vue'
import BlockHero from './BlockHero.vue'
import BlockHolder from './BlockHolder.vue'
import BlockInput from './BlockInput.vue'
import BlockList from './BlockList.vue'
import BlockMeters from './BlockMeters.vue'
import BlockMessage from './BlockMessage.vue'
import BlockPicture from './BlockPicture.vue'
import BlockSongs from './BlockSongs.vue'
import BlockText from './BlockText.vue'
import BlockButtons from './BlockButtons.vue'
import { usePageScene } from './scene'

const props = defineProps<{
  blocks: PageBlock[]
  /** 外面自己留了间隔，例如网格和 view 里面 */
  loose?: boolean
}>()

const { page } = usePageScene()

// 有几种里面又装着内容块，要等全部文件都读完了再取
const viewOf = (type: PageBlock['type']): Component | null => ({
  heading: BlockHeading, text: BlockText, note: BlockMessage, empty: BlockMessage, image: BlockPicture, icon: BlockPicture,
  button: BlockButtons, buttons: BlockButtons, list: BlockList, songs: BlockSongs, covers: BlockCovers, playlists: BlockCovers,
  stats: BlockMeters, bars: BlockMeters, progress: BlockMeters, divider: null, space: null,
  tabs: BlockChoice, chips: BlockChoice, pager: BlockHolder, grid: BlockHolder, view: BlockHolder,
  input: BlockInput, search: BlockInput, switch: BlockControl, select: BlockControl, slider: BlockControl,
  hero: BlockHero, chart: BlockChart,
} as Record<PageBlock['type'], Component | null>)[type]

/** 弹窗里也用同一套控件，所以控件自己不去找页面 */
const listenersOf = ({ type, key }: PageBlock) =>
  (viewOf(type) === BlockControl ? { onChange: (value: PageValue) => page.change(key, value) } : {})

const slots = computed(() => pageSlots(props.blocks).map(slot => ({ ...slot, view: viewOf(slot.block.type), listeners: listenersOf(slot.block), panel: isPanel(slot.block) })))
const isSticky = (block: PageBlock): boolean => 'sticky' in block && block.sticky && block.type !== 'pager'
const bleeds = (block: PageBlock): boolean => block.type === 'view' && block.bleed
const spaceOf = (block: PageBlock) => (block.type === 'space' ? { height: `${block.size}px` } : undefined)
</script>

<template>
  <div class="page-blocks">
    <div
      v-for="slot in slots"
      :key="slot.block.key"
      class="slot"
      :class="{
        panel: slot.panel, headed: slot.headed, 'joins-previous': slot.joinsPrevious, 'joins-next': slot.joinsNext,
        sticky: isSticky(slot.block), bleeds: bleeds(slot.block),
      }"
      :style="{ marginTop: loose || !slot.gap ? undefined : `${slot.gap}px` }"
    >
      <component :is="slot.view" v-if="slot.view" v-bind="slot.listeners" :block="slot.block" />
      <hr v-else-if="slot.block.type === 'divider'" class="divider" />
      <div v-else :style="spaceOf(slot.block)" />
    </div>
  </div>
</template>

<style scoped lang="scss">
@use './sticky.scss' as sticky;

.page-blocks {
  min-width: 0;
  width: 100%;
}

.slot { min-width: 0; }

.panel {
  border-radius: var(--radius-lg);
  background: var(--page-card, var(--md-surface-container-low));
  overflow: hidden;
}

.panel.joins-previous { position: relative; border-top-left-radius: 0; border-top-right-radius: 0; }
.panel.joins-next { border-bottom-left-radius: 0; border-bottom-right-radius: 0; }

.panel.joins-previous::before {
  content: '';
  position: absolute;
  top: 0;
  right: 0;
  left: 16px;
  height: 1px;
  background: var(--hairline);
}

.sticky { @include sticky.bar; }
[data-scrolled] .sticky::before { opacity: 1; }

.bleeds { margin-inline: calc(-1 * var(--page-inset, 0px)); }

.divider {
  height: 1px;
  margin: 0;
  border: 0;
  background: var(--hairline);
}
</style>
