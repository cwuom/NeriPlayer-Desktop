<script setup lang="ts">
// 首页栏目编辑器里的一层列表，像图层面板：拖手柄换位置，点眼睛显示或隐藏；大栏目可以展开，里面还是这个组件
import { computed, nextTick, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePointerListReorder } from '@/composables/usePointerListReorder'
import {
  dropHomeSection, homeChildGroup, homeGroupOrder, isHomeSectionVisible, moveHomeSection, setHomeSectionVisible,
  type HomeLayout, type HomeLayoutGroup,
} from '@/modules/home/homeLayout'
import { homeSectionTitleKey } from '@/modules/home/homeSectionTitles'
import { useSettingsStore } from '@/stores/settings'

const props = defineProps<{ group: HomeLayoutGroup; label: string }>()
const emit = defineEmits<{ announce: [message: string] }>()

const { t } = useI18n()
const settings = useSettingsStore()
const listRef = ref<HTMLElement | null>(null)
const expanded = ref(new Set<string>())

const titleOf = (id: string) => t(homeSectionTitleKey(id))
const rows = computed(() => homeGroupOrder(settings.homeLayout, props.group).map(id => ({
  id, title: titleOf(id), visible: isHomeSectionVisible(settings.homeLayout, id), children: homeChildGroup(id),
})))
// 信息流里的内容类型只能选看不看；设置读出来之前改动会被读入的值盖掉，先不让动
const sortable = computed(() => props.group !== 'feed')
const canEdit = computed(() => settings.isHydrated)

const {
  dragKey, dragOverKey, dragInsertPosition, dropIndicatorVisible, dropIndicatorY, dropIndicatorSnap, dragItemStyle, startDrag,
} = usePointerListReorder({
  listRef,
  itemSelector: `[data-layout-group="${props.group}"]`,
  getScrollContainer: findScrollContainer,
  canDrag: () => canEdit.value && sortable.value,
  onReorder: (id, targetId, position) => applyOrder(id, dropHomeSection(settings.homeLayout, props.group, id, targetId, position)),
})

/** 设置页和弹窗里滚动的不是同一层，按实际样式往上找，拖到边缘才能自动滚 */
function findScrollContainer(): HTMLElement | null {
  for (let element = listRef.value?.parentElement ?? null; element; element = element.parentElement) {
    const { overflowY } = getComputedStyle(element)
    if (overflowY === 'auto' || overflowY === 'scroll') return element
  }
  return null
}

function applyOrder(id: string, next: HomeLayout | null) {
  if (!next) return
  settings.homeLayout = next
  emit('announce', t('home.layout.moved', { name: titleOf(id), position: homeGroupOrder(next, props.group).indexOf(id) + 1 }))
}

async function moveBy(id: string, step: -1 | 1) {
  if (!canEdit.value) return
  const index = homeGroupOrder(settings.homeLayout, props.group).indexOf(id)
  applyOrder(id, moveHomeSection(settings.homeLayout, props.group, id, index + step))
  // 行在 DOM 里换了位置，焦点要跟着这一行的手柄
  await nextTick()
  listRef.value?.querySelector<HTMLElement>(`[data-handle="${id}"]`)?.focus()
}

function toggleVisible(id: string, visible: boolean) {
  settings.homeLayout = setHomeSectionVisible(settings.homeLayout, id, visible)
}

function toggleExpanded(id: string) {
  const next = new Set(expanded.value)
  if (!next.delete(id)) next.add(id)
  expanded.value = next
}
</script>

<template>
  <div ref="listRef" class="layout-list" role="list" :aria-label="label">
    <div
      class="drop-indicator"
      :class="{ visible: dropIndicatorVisible, snap: dropIndicatorSnap }"
      :style="{ transform: `translate3d(0, ${dropIndicatorY}px, 0)` }"
      aria-hidden="true"
    />
    <!-- 拖拽中关掉 move 过渡，松手后再用 FLIP 归位，免得和指针跟随打架 -->
    <TransitionGroup :name="dragKey ? 'layout-static' : 'layout-reorder'">
      <div
        v-for="row in rows"
        :key="row.id"
        class="layout-item"
        role="listitem"
        :class="{
          dragging: dragKey === row.id,
          'over-before': dragOverKey === row.id && dragInsertPosition === 'before',
          'over-after': dragOverKey === row.id && dragInsertPosition === 'after',
        }"
        :data-layout-group="group"
        :data-drag-key="row.id"
        :style="dragItemStyle(row.id)"
      >
        <div class="layout-row" :class="{ off: !row.visible }">
          <button
            v-if="sortable"
            type="button"
            class="layout-handle"
            :disabled="!canEdit"
            :data-handle="row.id"
            :aria-label="t('home.layout.reorder', { name: row.title })"
            :title="t('common.drag_to_reorder')"
            @pointerdown="startDrag($event, row.id)"
            @keydown.up.stop.prevent="moveBy(row.id, -1)"
            @keydown.down.stop.prevent="moveBy(row.id, 1)"
          ><span class="material-symbols-rounded" aria-hidden="true">drag_indicator</span></button>
          <button
            v-if="row.children"
            type="button"
            class="layout-name expandable"
            :aria-expanded="expanded.has(row.id)"
            @click="toggleExpanded(row.id)"
          >
            <span>{{ row.title }}</span>
            <span class="material-symbols-rounded layout-chevron" aria-hidden="true">expand_more</span>
          </button>
          <span v-else class="layout-name">{{ row.title }}</span>
          <button
            type="button"
            class="layout-eye"
            role="switch"
            :disabled="!canEdit"
            :aria-checked="row.visible"
            :aria-label="row.title"
            :title="t(row.visible ? 'home.layout.hide' : 'home.layout.show')"
            @click="toggleVisible(row.id, !row.visible)"
          ><span class="material-symbols-rounded" aria-hidden="true">{{ row.visible ? 'visibility' : 'visibility_off' }}</span></button>
        </div>
        <div v-if="row.children" class="layout-children" :class="{ open: expanded.has(row.id) }" :inert="!expanded.has(row.id)">
          <div><HomeLayoutList :group="row.children" :label="row.title" @announce="emit('announce', $event)" /></div>
        </div>
      </div>
    </TransitionGroup>
  </div>
</template>

<style scoped lang="scss">
.layout-list { position: relative; min-width: 0; }

.layout-item {
  position: relative;
  border-radius: var(--radius-sm);
  transition: transform 170ms cubic-bezier(0.2, 0, 0, 1), background var(--duration-short), box-shadow var(--duration-short);

  /* 拖动中的行跟着指针走 */
  &.dragging {
    z-index: 3;
    transform: translate3d(0, var(--drag-offset, 0px), 0);
    background: var(--md-surface-container-highest);
    box-shadow: var(--shadow-2);
    transition: background var(--duration-short), box-shadow var(--duration-short);
  }
  &.over-before { transform: translate3d(0, 3px, 0); }
  &.over-after { transform: translate3d(0, -3px, 0); }
  &.layout-reorder-move { transition: transform 260ms cubic-bezier(0.2, 0, 0, 1); }
}

.layout-row {
  display: flex;
  align-items: center;
  gap: 4px;
  height: 34px;
  border-radius: var(--radius-sm);
  transition: background var(--duration-short);

  &:hover { background: var(--state-hover); }
  &.off .layout-name { color: var(--md-on-surface-variant); opacity: 0.6; }
}

.layout-handle,
.layout-eye {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 30px;
  height: 30px;
  border-radius: var(--radius-sm);
  color: var(--md-on-surface-variant);
  transition: background var(--duration-short), color var(--duration-short), opacity var(--duration-short);

  .material-symbols-rounded { font-size: 18px; }
  &:hover:not(:disabled) { background: var(--state-hover); color: var(--md-on-surface); }
  &:disabled { opacity: 0.4; cursor: default; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.layout-handle { cursor: grab; touch-action: none; &:active { cursor: grabbing; } }

.layout-name {
  display: flex;
  align-items: center;
  flex: 1;
  gap: 4px;
  min-width: 0;
  height: 100%;
  padding: 0 6px;
  border-radius: var(--radius-sm);
  font-size: var(--fs-13);
  text-align: left;
  color: var(--md-on-surface);
  transition: opacity var(--duration-short), color var(--duration-short);

  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.layout-chevron {
  font-size: 18px;
  color: var(--md-on-surface-variant);
  transition: transform 220ms var(--ease-emphasized);
  [aria-expanded='true'] > & { transform: rotate(180deg); }
}

/* 高度用 grid 行从 0fr 展到 1fr，不需要量内容高度 */
.layout-children {
  display: grid;
  grid-template-rows: 0fr;
  opacity: 0;
  transition: grid-template-rows 240ms var(--ease-emphasized), opacity 180ms var(--ease-standard);

  > div {
    min-height: 0;
    overflow: hidden;
    margin-left: 14px;
    padding-left: 10px;
    border-left: 1px solid var(--hairline);
  }
  &.open { grid-template-rows: 1fr; opacity: 1; }
}

.drop-indicator {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  z-index: 4;
  height: 2px;
  border-radius: 1px;
  background: var(--md-primary);
  opacity: 0;
  pointer-events: none;
  transition: transform 170ms cubic-bezier(0.2, 0, 0, 1), opacity 120ms ease-out;
  &.visible { opacity: 1; }
  &.snap { transition: opacity 120ms ease-out; }
}

@media (prefers-reduced-motion: reduce) {
  .layout-item, .layout-item.layout-reorder-move, .layout-children, .layout-chevron, .drop-indicator { transition: none; }
}
</style>
