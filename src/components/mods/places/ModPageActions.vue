<script setup lang="ts">
// 页面标题旁边的按钮。放不下的收进三个点里
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import PageButtonView from '@/components/mods/page/PageButtonView.vue'
import { usePageScene } from '@/components/mods/page/scene'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import { splitButtons } from '@/modules/mods/places/bars'
import type { ContextMenuActionItem } from '@/utils/contextMenu'

const props = withDefaults(defineProps<{ shown?: number }>(), { shown: 4 })
const { t } = useI18n()
const { page, isRunning } = usePageScene()

const split = computed(() => splitButtons(page.available.value ? page.state.value.actions : [], props.shown))
const menu = ref({ open: false, x: 0, y: 0 })
const items = computed(() => split.value.rest.map((button, index) => ({
  id: String(index), label: button.title, disabled: !button.enabled || !button.action || isRunning(button.action), danger: button.style === 'danger',
})))

function open(event: MouseEvent) {
  menu.value = { open: true, x: event.clientX, y: event.clientY }
}

function choose({ id }: ContextMenuActionItem) {
  const action = split.value.rest[Number(id)]?.action
  if (action) page.act(action)
}
</script>

<template>
  <PageButtonView v-for="(button, index) in split.visible" :key="index" :button="button" compact />
  <button v-if="split.rest.length" type="button" class="page-action-more" :aria-label="t('home.more')" :title="t('home.more')" @click="open">
    <span class="material-symbols-rounded">more_horiz</span>
  </button>
  <ContextMenu v-model:open="menu.open" :x="menu.x" :y="menu.y" :items="items" @click="choose" />
</template>

<style scoped lang="scss">
.page-action-more {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 36px;
  height: 36px;
  border: 0;
  border-radius: 50%;
  background: none;
  color: var(--md-on-surface-variant);
  cursor: pointer;

  &:hover { background: var(--state-hover); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
  .material-symbols-rounded { font-size: 20px; }
}
</style>
