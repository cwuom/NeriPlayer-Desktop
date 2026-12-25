<script setup lang="ts">
// 一列行。手机上左右滑出来的按钮在这里放进右键和三个点的菜单
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ModIconView from '@/components/mods/ModIconView.vue'
import { useRenderWindow } from '@/components/server/useRenderWindow'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import type { ListBlock, PageButton, PageRow } from '@/modules/mods/page/model'
import type { ContextMenuActionItem } from '@/utils/contextMenu'
import PageButtonView from './PageButtonView.vue'
import PageMore from './PageMore.vue'
import PagePictureView from './PagePictureView.vue'
import { usePageScene } from './scene'

const props = defineProps<{ block: ListBlock }>()
const { t } = useI18n()
const { page, isRunning } = usePageScene()
const { visibleItems, hasMore, sentinel } = useRenderWindow(() => props.block.items, () => props.block.key)

const menuOf = (row: PageRow): PageButton[] =>
  [...row.menu, row.swipe?.start, row.swipe?.end].filter((button): button is PageButton => !!button?.action)
const canPress = (row: PageRow) => row.enabled && !!row.action

const menu = ref({ open: false, x: 0, y: 0 })
const buttons = ref<PageButton[]>([])
const items = computed<ContextMenuActionItem[]>(() => buttons.value.map((button, index) => (
  { id: String(index), label: button.title, disabled: !button.enabled || isRunning(button.action), danger: button.style === 'danger' }
)))

function openMenu(event: MouseEvent, row: PageRow) {
  buttons.value = menuOf(row)
  if (!buttons.value.length) return
  event.preventDefault()
  menu.value = { open: true, x: event.clientX, y: event.clientY }
}

function choose({ id }: ContextMenuActionItem) {
  const action = buttons.value[Number(id)]?.action
  if (action) page.act(action)
}

function press(row: PageRow) {
  if (canPress(row) && row.action && !isRunning(row.action)) page.act(row.action)
}
</script>

<template>
  <div v-if="block.items.length || block.paging" class="page-list">
    <div
      v-for="row in visibleItems"
      :key="row.key"
      class="row"
      :class="{ pressable: canPress(row), disabled: !row.enabled, danger: row.danger, running: isRunning(row.action) }"
      @click="press(row)"
      @contextmenu="openMenu($event, row)"
    >
      <span v-if="row.cover" class="cover"><PagePictureView :src="row.cover" :icon="row.icon" /></span>
      <ModIconView v-else-if="row.icon" class="mark" :icon="row.icon" :size="22" />
      <span class="words">
        <button v-if="canPress(row)" type="button" class="title" :aria-busy="isRunning(row.action) || undefined" @click.stop="press(row)">{{ row.title }}</button>
        <span v-else class="title">{{ row.title }}</span>
        <span v-if="row.detail" class="detail">{{ row.detail }}</span>
      </span>
      <span v-if="row.value" class="value">{{ row.value }}</span>
      <PageButtonView v-for="(button, index) in row.buttons" :key="index" :button="button" compact />
      <button v-if="menuOf(row).length" type="button" class="dots" :aria-label="t('home.more')" @click.stop="openMenu($event, row)">
        <span class="material-symbols-rounded">more_horiz</span>
      </button>
      <span v-else-if="row.action?.open" class="material-symbols-rounded chevron" aria-hidden="true">chevron_right</span>
    </div>
    <div v-if="hasMore" ref="sentinel" />
    <PageMore v-else-if="block.paging" :block-key="block.key" :paging="block.paging" />
    <ContextMenu v-model:open="menu.open" :x="menu.x" :y="menu.y" :items="items" @click="choose" />
  </div>
</template>

<style scoped lang="scss">
.row {
  position: relative;
  display: flex;
  align-items: center;
  gap: 12px;
  min-height: 52px;
  padding: 8px 14px 8px 16px;
  transition: background var(--duration-short);
}

.row + .row::before {
  content: '';
  position: absolute;
  top: 0;
  right: 0;
  left: 16px;
  height: 1px;
  background: var(--hairline);
}

.pressable { cursor: pointer; }
.pressable:hover { background: color-mix(in srgb, var(--md-on-surface) 5%, transparent); }
.disabled { opacity: 0.45; }
.running { opacity: 0.6; }

.cover { position: relative; flex-shrink: 0; width: 42px; height: 42px; border-radius: var(--radius-sm); }
.mark { color: var(--page-ink-soft); }
.words { display: flex; flex: 1; flex-direction: column; min-width: 0; gap: 1px; }

.title {
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font-family: inherit;
  font-size: var(--fs-14);
  line-height: 1.4;
  text-align: left;
  overflow-wrap: anywhere;
}

button.title { cursor: pointer; }
button.title:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 3px; border-radius: 3px; }

.danger { .title, .mark { color: var(--md-error); } }
.detail { color: var(--page-ink-soft); font-size: var(--fs-12); line-height: 1.45; overflow-wrap: anywhere; }
.value { flex-shrink: 0; max-width: 42%; color: var(--page-ink-soft); font-size: var(--fs-13); text-align: right; overflow-wrap: anywhere; }
.chevron { flex-shrink: 0; color: var(--page-ink-soft); font-size: 20px; opacity: 0.7; }

.dots {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 32px;
  height: 32px;
  border: 0;
  border-radius: 50%;
  background: none;
  color: var(--page-ink-soft);
  cursor: pointer;

  &:hover { background: color-mix(in srgb, var(--md-on-surface) 8%, transparent); }
  .material-symbols-rounded { font-size: 20px; }
}
</style>
