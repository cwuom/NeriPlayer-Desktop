<script setup lang="ts">
// 封面卡片：方的、圆的或者宽的，排成网格或者横着的一排
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRenderWindow } from '@/components/server/useRenderWindow'
import { useScrollRow } from '@/composables/useScrollRow'
import type { CoversBlock, PageCover } from '@/modules/mods/page/model'
import PageButtonView from './PageButtonView.vue'
import PageMore from './PageMore.vue'
import PagePictureView from './PagePictureView.vue'
import PageShelfNav from './PageShelfNav.vue'
import { usePageScene } from './scene'

const props = defineProps<{ block: CoversBlock }>()
/** 网格里每张至少多宽，和横着排时每张多宽 */
const WIDTHS = { square: [150, 160], round: [104, 118], wide: [170, 236] } as const

const { t } = useI18n()
const { page, isRunning } = usePageScene()
const { visibleItems, hasMore, sentinel } = useRenderWindow(() => props.block.items, () => props.block.key)
const rowRef = ref<HTMLElement | null>(null)
const { canPrev, canNext, updateEdges, page: turn } = useScrollRow(rowRef)

const layout = computed(() => {
  const [least, fixed] = WIDTHS[props.block.shape]
  if (props.block.grid) return { gridTemplateColumns: `repeat(auto-fill, minmax(min(${least}px, 44%), 1fr))` }
  return { gridAutoColumns: `${fixed}px`, gridTemplateRows: `repeat(${Math.max(1, props.block.rows)}, auto)` }
})
const detailOf = (cover: PageCover) =>
  [cover.count == null ? '' : t('player.track_count', { count: cover.count }), cover.detail].filter(Boolean).join(' · ')

function press(cover: PageCover) {
  if (cover.action && !isRunning(cover.action)) page.act(cover.action)
}
</script>

<template>
  <div class="page-covers" :class="block.shape">
    <PageShelfNav v-if="!block.grid" :can-prev="canPrev" :can-next="canNext" @turn="turn" />
    <div ref="rowRef" :class="block.grid ? 'grid' : 'shelf'" :style="layout" @scroll.passive="updateEdges">
      <div v-for="cover in visibleItems" :key="cover.key" class="card" :class="{ running: isRunning(cover.action) }">
        <component :is="cover.action ? 'button' : 'div'" class="open" :type="cover.action ? 'button' : undefined" @click="press(cover)">
          <span class="art">
            <PagePictureView :src="cover.cover" :icon="cover.icon" :icon-size="40" />
            <span v-if="cover.badge" class="badge">{{ cover.badge }}</span>
          </span>
          <span class="title">{{ cover.title }}</span>
          <span v-if="detailOf(cover)" class="detail">{{ detailOf(cover) }}</span>
        </component>
        <span v-if="cover.overlay" class="overlay"><PageButtonView :button="cover.overlay" floating /></span>
      </div>
      <div v-if="hasMore" ref="sentinel" />
      <PageMore v-else-if="block.paging" :block-key="block.key" :paging="block.paging" :sideways="!block.grid" />
    </div>
  </div>
</template>

<style scoped lang="scss">
@use './shelf.scss' as shelf;

.page-covers { position: relative; min-width: 0; }
.grid { display: grid; gap: 18px 14px; }
.shelf { @include shelf.row; gap: 16px 14px; padding-top: 4px; padding-bottom: 6px; }
.card { position: relative; min-width: 0; }
.running { opacity: 0.6; }

.open {
  display: flex;
  flex-direction: column;
  width: 100%;
  min-width: 0;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font-family: inherit;
  text-align: left;
}

button.open { cursor: pointer; }
button.open:focus-visible { outline: none; }
button.open:focus-visible .art { outline: 2px solid var(--md-primary); outline-offset: 2px; }

.art {
  position: relative;
  display: block;
  width: 100%;
  padding-top: 100%;
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-1);
  transition: transform 260ms var(--spring-soft), box-shadow 260ms ease-out;
}

button.open:hover .art { transform: translateY(-3px); box-shadow: var(--shadow-2); }
.wide .art { padding-top: 56.25%; }
.round .art { border-radius: 50%; }
.round .open { text-align: center; }

.badge {
  position: absolute;
  top: 7px;
  left: 7px;
  max-width: calc(100% - 14px);
  padding: 2px 7px;
  border-radius: 7px;
  background: rgb(0 0 0 / 0.56);
  color: #fff;
  font-size: var(--fs-11);
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.overlay { position: absolute; top: 0; right: 0; left: 0; padding-top: 100%; pointer-events: none; }
.overlay > * { position: absolute; right: 8px; bottom: 8px; pointer-events: auto; }
.wide .overlay { padding-top: 56.25%; }

.title {
  display: -webkit-box;
  margin-top: 8px;
  overflow: hidden;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  font-size: var(--fs-13);
  font-weight: 550;
  line-height: 1.4;
  overflow-wrap: anywhere;
}

.detail { margin-top: 1px; overflow: hidden; color: var(--page-ink-soft); font-size: var(--fs-12); line-height: 1.45; text-overflow: ellipsis; white-space: nowrap; }
</style>
