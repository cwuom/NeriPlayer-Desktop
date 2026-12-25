<script setup lang="ts">
// 里面还装着别的内容块的几种：左右翻的几页、网格，和自己排版的 view
import { computed } from 'vue'
import { alignCss, boxCss, edgesCss, inkVariables, justifyCss, stackJustifyCss, type CssStyle } from '@/modules/mods/page/css'
import type { GridBlock, PageBlock, PagerBlock, ViewBlock } from '@/modules/mods/page/model'
import { pagerPage } from '@/modules/mods/page/values'
import BlockChoice from './BlockChoice.vue'
import PageBlocks from './PageBlocks.vue'
import { usePageScene } from './scene'

const props = defineProps<{ block: PagerBlock | GridBlock | ViewBlock }>()
const { page } = usePageScene()

const shownPage = computed(() => (props.block.type === 'pager' ? pagerPage(props.block) : null))

const gridStyle = (block: GridBlock): CssStyle => ({
  gap: `${block.gap}px`,
  gridTemplateColumns: block.columns
    ? `repeat(${block.columns}, minmax(0, 1fr))` : `repeat(auto-fill, minmax(min(${block.minWidth}px, 100%), 1fr))`,
})

/** 横着滚的一排把内边距留在里面，滚到头时两边还有空 */
function viewStyle(block: ViewBlock): CssStyle {
  const { style, layout, scroll } = block
  const stack = layout === 'stack'
  return {
    ...boxCss(style, !scroll), ...inkVariables(style),
    ...(scroll ? { padding: edgesCss(style.padding) } : {}),
    gap: `${style.gap}px`,
    alignItems: alignCss(style.align),
    justifyContent: stack ? undefined! : justifyCss(style.justify),
    ...(stack ? { justifyItems: stackJustifyCss(style.justify) } : {}),
  }
}
const boxStyle = computed(() => {
  const { block } = props
  if (block.type === 'grid') return gridStyle(block)
  return block.type === 'view' ? viewStyle(block) : undefined
})

const styleOf = (block: PageBlock) => ('box' in block ? block.box : 'style' in block && typeof block.style === 'object' ? block.style : null)
/** 横着排时按 `weight` 分宽度。竖着排时要有高度才分得开 */
function itemStyle(item: PageBlock): CssStyle | undefined {
  const { block } = props
  if (block.type !== 'view') return undefined
  const style = styleOf(item)
  const row = block.layout === 'row'
  if (style?.weight && !block.scroll && (row || block.layout === 'column' && (block.style.height || block.style.ratio))) {
    return { flex: `${style.weight} 1 0px`, minWidth: '0' }
  }
  // 百分比要从这一层算起，里面那一层占满就行
  if (style?.width && style.width.px == null) return { width: `${(style.width.part ?? 1) * 100}%`, flexShrink: 1 }
  return !style && block.layout === 'column' ? { width: '100%' } : undefined
}
const filled = (item: PageBlock) => !!itemStyle(item)

function press(event: Event) {
  const { block } = props
  if (block.type !== 'view' || !block.action) return
  event.stopPropagation()
  page.act(block.action)
}

/** 手机上的长按，在这里是右键 */
function pressLong(event: MouseEvent) {
  const { block } = props
  if (block.type !== 'view' || !block.longAction) return
  event.preventDefault()
  event.stopPropagation()
  page.act(block.longAction)
}
</script>

<template>
  <div v-if="block.type === 'pager'" class="page-pager">
    <div v-if="block.pages.length > 1" class="heads" :class="{ sticky: block.sticky }"><BlockChoice :block="block" /></div>
    <PageBlocks v-if="shownPage" :key="shownPage.key" class="sheet" :blocks="shownPage.blocks" />
  </div>
  <div v-else-if="block.type === 'grid'" class="page-grid" :style="boxStyle">
    <PageBlocks v-for="item in block.inside" :key="item.key" :blocks="[item]" loose />
  </div>
  <div
    v-else
    class="page-view"
    :class="[block.layout, { sliding: block.scroll, animate: block.animate, pressable: block.action }]"
    :style="boxStyle"
    :role="block.action ? 'button' : undefined"
    :tabindex="block.action ? 0 : undefined"
    :aria-label="block.title || undefined"
    @click="press"
    @keydown.enter.self="press"
    @contextmenu="pressLong"
  >
    <div v-for="item in block.inside" :key="item.key" class="item" :class="{ filled: filled(item) }" :style="itemStyle(item)">
      <PageBlocks :blocks="[item]" loose />
    </div>
  </div>
</template>

<style scoped lang="scss">
@use './sticky.scss' as sticky;

.heads { margin-bottom: 14px; }
.heads.sticky { @include sticky.bar; }
[data-scrolled] .heads.sticky::before { opacity: 1; }

.sheet { animation: sheet-in 220ms var(--ease-standard); }
@keyframes sheet-in { from { opacity: 0; } }

.page-grid { display: grid; align-items: start; }

.page-view { position: relative; box-sizing: border-box; display: flex; min-width: 0; max-width: 100%; }
.column { flex-direction: column; }
.row, .flow { flex-direction: row; }
.flow { flex-wrap: wrap; }
.sliding { overflow-x: auto; overflow-y: hidden; scrollbar-width: none; }
.sliding::-webkit-scrollbar { display: none; }
.sliding > .item { flex-shrink: 0; }

.stack { display: grid; }
.stack > .item { grid-area: 1 / 1; }

.item { min-width: 0; max-width: 100%; }
.item:not(.filled) > :deep(.page-blocks) { width: auto; }
.sliding > .item { max-width: none; }

/* 宽度已经由外面这一层分好了，里面写的百分比不再算一次 */
.filled > :deep(.page-blocks > .slot > .page-view) { width: 100% !important; }

.animate { transition: transform 320ms var(--ease-standard), background-color 320ms var(--ease-standard), opacity 320ms var(--ease-standard); }
.pressable { cursor: pointer; }
.pressable:hover { filter: brightness(1.03); }
.pressable:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
</style>
