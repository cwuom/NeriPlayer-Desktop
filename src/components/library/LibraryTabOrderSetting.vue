<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePointerListReorder } from '@/composables/usePointerListReorder'
import {
  dropLibraryTab,
  isLibraryTabKey,
  libraryTabDisplayOrder,
  moveLibraryTab,
  type LibraryTabKey,
} from '@/modules/library/libraryTabOrder'
import { useSettingsStore } from '@/stores/settings'
import { useLibraryTabMeta } from './useLibraryTabs'

// 设置页「媒体库标签顺序」（对齐 Android SettingsLibraryTabOrderCard）：拖手柄或点箭头排序，
// 排在第一的标签就是进入媒体库时默认打开的那个
const { t } = useI18n()
const settings = useSettingsStore()
const tabMeta = useLibraryTabMeta()
const listRef = ref<HTMLElement | null>(null)
const announcement = ref('')

const tabs = computed(() => libraryTabDisplayOrder(settings.libraryTabOrder).map(tabMeta))
const customized = computed(() => settings.libraryTabOrder.length > 0)
// 设置读出来之前改顺序会被读入的值盖掉，先不让动
const canReorder = computed(() => settings.isHydrated)

const {
  dragKey,
  dragOverKey,
  dragInsertPosition,
  dropIndicatorVisible,
  dropIndicatorY,
  dropIndicatorSnap,
  dragItemStyle,
  startDrag,
} = usePointerListReorder({
  listRef,
  itemSelector: '.tab-order-row',
  getScrollContainer: findScrollContainer,
  canDrag: () => canReorder.value,
  onReorder: (fromKey, toKey, position) => {
    if (!isLibraryTabKey(fromKey) || !isLibraryTabKey(toKey)) return
    applyOrder(fromKey, dropLibraryTab(settings.libraryTabOrder, fromKey, toKey, position))
  },
})

// 设置页宽屏时右栏 .settings-content-scroll 自己滚动，窄屏时退化成整页 .content 滚动，
// 按实际样式往上找，拖到边缘才能自动滚到屏幕外的行
function findScrollContainer(): HTMLElement | null {
  for (let element = listRef.value?.parentElement ?? null; element; element = element.parentElement) {
    const { overflowY } = getComputedStyle(element)
    if (overflowY === 'auto' || overflowY === 'scroll') return element
  }
  return null
}

function applyOrder(key: LibraryTabKey, order: LibraryTabKey[] | null) {
  if (!order) return
  settings.libraryTabOrder = order
  const position = libraryTabDisplayOrder(order).indexOf(key) + 1
  announcement.value = t('settings.library_tab_order_moved', { name: tabMeta(key).label, position })
}

async function moveBy(key: LibraryTabKey, offset: -1 | 1) {
  const index = tabs.value.findIndex(tab => tab.key === key)
  // 到首尾时按钮只标 aria-disabled 不真禁用，焦点不会丢，连按也不会弹回去
  if (!canReorder.value || !tabs.value[index + offset]) return
  applyOrder(key, moveLibraryTab(settings.libraryTabOrder, key, index + offset))
  // 行在 DOM 里换了位置，焦点要跟着这一行的同一个按钮
  await nextTick()
  listRef.value?.querySelector<HTMLButtonElement>(`[data-drag-key="${key}"] [data-move="${offset}"]`)?.focus()
}

async function resetOrder() {
  settings.libraryTabOrder = []
  announcement.value = t('settings.library_tab_order_reset_done')
  // 重置按钮随之消失，焦点挪到列表里，免得掉回页面开头
  await nextTick()
  listRef.value?.querySelector<HTMLButtonElement>('[data-move]:not([aria-disabled="true"])')?.focus()
}
</script>

<template>
  <div class="setting-card tab-order-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">reorder</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ t('settings.library_tab_order') }}</div>
      <div class="setting-desc">{{ t('settings.library_tab_order_desc') }}</div>
    </div>
    <Transition name="tab-order-pop">
      <button v-if="customized" class="m3-chip sm" type="button" :disabled="!canReorder" @click="resetOrder">
        {{ t('settings.library_tab_order_reset') }}
      </button>
    </Transition>

    <div ref="listRef" class="tab-order-list" role="list" :aria-label="t('settings.library_tab_order')">
      <div
        class="drop-indicator"
        :class="{ visible: dropIndicatorVisible, snap: dropIndicatorSnap }"
        :style="{ transform: `translate3d(0, ${dropIndicatorY}px, 0)` }"
        aria-hidden="true"
      />
      <!-- 拖拽中关掉 move 过渡，松手后再用 FLIP 归位，免得和指针跟随打架 -->
      <TransitionGroup :name="dragKey ? 'tab-reorder-static' : 'tab-reorder'">
        <div
          v-for="(tab, index) in tabs"
          :key="tab.key"
          class="tab-order-row"
          role="listitem"
          :class="{
            dragging: dragKey === tab.key,
            'drag-over-before': dragOverKey === tab.key && dragInsertPosition === 'before',
            'drag-over-after': dragOverKey === tab.key && dragInsertPosition === 'after',
          }"
          :data-drag-key="tab.key"
          :style="dragItemStyle(tab.key)"
        >
          <span
            class="tab-order-handle material-symbols-rounded"
            :class="{ disabled: !canReorder }"
            :title="t('common.drag_to_reorder')"
            aria-hidden="true"
            @pointerdown="startDrag($event, tab.key)"
          >drag_indicator</span>
          <span v-if="tab.brandIcon" class="tab-order-brand" :style="{ maskImage: `url('${tab.brandIcon}')` }" aria-hidden="true" />
          <span v-else class="material-symbols-rounded tab-order-icon" aria-hidden="true">{{ tab.icon }}</span>
          <span class="tab-order-label">{{ tab.label }}</span>
          <Transition name="tab-order-pop">
            <span v-if="index === 0" class="tab-order-first">{{ t('settings.library_tab_order_first') }}</span>
          </Transition>
          <button
            class="tab-order-arrow"
            type="button"
            data-move="-1"
            :disabled="!canReorder"
            :aria-disabled="index === 0"
            :aria-label="t('settings.library_tab_order_move_up', { name: tab.label })"
            :title="t('settings.library_tab_order_move_up', { name: tab.label })"
            @click="moveBy(tab.key, -1)"
          ><span class="material-symbols-rounded" aria-hidden="true">arrow_upward</span></button>
          <button
            class="tab-order-arrow"
            type="button"
            data-move="1"
            :disabled="!canReorder"
            :aria-disabled="index === tabs.length - 1"
            :aria-label="t('settings.library_tab_order_move_down', { name: tab.label })"
            :title="t('settings.library_tab_order_move_down', { name: tab.label })"
            @click="moveBy(tab.key, 1)"
          ><span class="material-symbols-rounded" aria-hidden="true">arrow_downward</span></button>
        </div>
      </TransitionGroup>
    </div>
    <span class="visually-hidden" aria-live="polite">{{ announcement }}</span>
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;
@include primitives.chip;

.tab-order-card {
  flex-wrap: wrap;
  align-items: center;
}

.tab-order-list {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 2px;
  flex-basis: 100%;
  min-width: 0;
  margin-left: 50px;
}

.tab-order-row {
  position: relative;
  display: flex;
  align-items: center;
  gap: 10px;
  min-height: 44px;
  padding: 4px 6px 4px 2px;
  border-radius: var(--radius-md);
  color: var(--md-on-surface);
  transition:
    transform 170ms cubic-bezier(0.2, 0, 0, 1),
    background var(--duration-short) var(--ease-standard),
    box-shadow var(--duration-short) var(--ease-standard);

  &:hover { background: color-mix(in srgb, var(--md-on-surface) 4%, transparent); }

  /* 拖拽中的行跟随指针并浮起 */
  &.dragging {
    z-index: 3;
    transform: translate3d(0, var(--drag-offset, 0px), 0) scale(1.01);
    background: var(--md-surface-container-high);
    box-shadow:
      0 12px 28px rgba(0, 0, 0, 0.16),
      0 3px 8px color-mix(in srgb, var(--md-primary) 10%, transparent);
    transition:
      background var(--duration-short) var(--ease-standard),
      box-shadow var(--duration-short) var(--ease-standard);
  }

  /* 目标行让出一点位置，配合落点指示线 */
  &.drag-over-before { transform: translate3d(0, 4px, 0); }
  &.drag-over-after { transform: translate3d(0, -4px, 0); }
}

.tab-order-handle {
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  width: 28px;
  height: 32px;
  border-radius: var(--radius-sm);
  font-size: 20px;
  color: var(--md-on-surface-variant);
  cursor: grab;
  touch-action: none;
  transition: background var(--duration-short), color var(--duration-short);

  &:hover { color: var(--md-on-surface); background: var(--md-surface-container-high); }
  &:active { cursor: grabbing; }

  &.disabled {
    opacity: 0.4;
    cursor: default;
    pointer-events: none;
  }
}

.tab-order-icon {
  flex-shrink: 0;
  font-size: 20px;
  color: var(--md-on-surface-variant);
}

.tab-order-brand {
  display: inline-block;
  flex-shrink: 0;
  width: 20px;
  height: 20px;
  background: var(--md-on-surface-variant);
  mask-size: contain;
  mask-repeat: no-repeat;
  mask-position: center;
}

.tab-order-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  font-size: var(--fs-14);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.tab-order-first {
  flex-shrink: 0;
  padding: 2px 8px;
  border-radius: var(--radius-full);
  font-size: var(--fs-12);
  font-weight: 600;
  color: var(--md-on-primary-container);
  background: color-mix(in srgb, var(--md-primary) 14%, var(--md-surface-container-low));
}

.tab-order-arrow {
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  width: 32px;
  height: 32px;
  padding: 0;
  border: 0;
  border-radius: var(--radius-full);
  color: var(--md-on-surface-variant);
  background: transparent;
  cursor: pointer;
  transition: background var(--duration-short), color var(--duration-short), opacity var(--duration-short);

  > .material-symbols-rounded { font-size: 18px; }

  &:hover:not(:disabled, [aria-disabled='true']) { color: var(--md-on-surface); background: var(--md-surface-container-high); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 1px; }
  &:disabled,
  &[aria-disabled='true'] { opacity: 0.3; cursor: default; }
}

/* 单实例落点指示线：换目标时整体平移 */
.drop-indicator {
  position: absolute;
  top: 0;
  left: 8px;
  right: 8px;
  z-index: 2;
  height: 3px;
  border-radius: var(--radius-full);
  background: color-mix(in srgb, var(--md-primary) 88%, white);
  box-shadow: 0 0 0 4px color-mix(in srgb, var(--md-primary) 12%, transparent);
  opacity: 0;
  pointer-events: none;
  transition:
    transform 170ms cubic-bezier(0.2, 0, 0, 1),
    opacity 120ms ease-out;

  &.visible { opacity: 1; }
  &.snap { transition: opacity 120ms ease-out; }
}

/* 「默认打开」徽标与重置按钮的出现、消失 */
.tab-order-pop-enter-active {
  transition:
    opacity var(--duration-short) var(--ease-decelerate),
    transform var(--duration-short) var(--ease-decelerate);
}

.tab-order-pop-leave-active {
  transition: opacity 100ms var(--ease-accelerate);
}

.tab-order-pop-enter-from {
  opacity: 0;
  transform: scale(0.85);
}

.tab-order-pop-leave-to { opacity: 0; }

/* 箭头或拖拽改完顺序后，各行用 FLIP 滑到新位置 */
.tab-order-row.tab-reorder-move { transition: transform 280ms cubic-bezier(0.2, 0, 0, 1); }

/* 只给读屏播报排序结果，不占版面 */
.visually-hidden {
  position: absolute;
  width: 1px;
  height: 1px;
  margin: -1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}

@media (max-width: 640px) {
  .tab-order-list { margin-left: 0; }
}

@media (prefers-reduced-motion: reduce) {
  .tab-order-row,
  .tab-order-row.tab-reorder-move,
  .tab-order-pop-enter-active,
  .tab-order-pop-leave-active,
  .drop-indicator { transition: none; }
}
</style>
