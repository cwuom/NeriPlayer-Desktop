<script setup lang="ts">
// 一张卡片，里面是模组的一页。还没有内容、没载入成功时什么都不画，不打扰用户
import { computed, onActivated, onBeforeUnmount, onDeactivated } from 'vue'
import { providePage } from '@/components/mods/page/scene'
import type { PlacedCard } from '@/modules/mods/places/bars'
import { cardBlocks } from '@/modules/mods/page/tree'
import type { ModPageTarget } from '@/modules/mods/types'
import { openModTarget } from '@/stores/mods/screen/navigation'
import { OpenedModPage } from '@/stores/mods/screen/pages'
import ModPageBody from './ModPageBody.vue'

/** `target` 已经带上了正在看的歌单、专辑或歌手 */
const props = defineProps<{ card: PlacedCard, target: ModPageTarget }>()

const page = new OpenedModPage({ modId: props.card.modId, target: props.target })
providePage(page)
onActivated(() => page.setShown(true))
onDeactivated(() => page.setShown(false))
onBeforeUnmount(() => page.close())

const state = computed(() => page.state.value)
const blocks = computed(() => cardBlocks(state.value.blocks))
const visible = computed(() => page.available.value && state.value.ready && !state.value.error && blocks.value.length > 0)
const title = computed(() => props.card.title ?? state.value.title)
</script>

<template>
  <section v-if="visible" class="mod-place-card" :aria-label="title">
    <button type="button" class="head" @click="openModTarget(card.modId, target)">
      <strong class="title">{{ title }}</strong>
      <span class="from">{{ card.modName }}</span>
      <span class="material-symbols-rounded" aria-hidden="true">chevron_right</span>
    </button>
    <div class="content"><ModPageBody :blocks="blocks" /></div>
  </section>
</template>

<style scoped lang="scss">
.mod-place-card {
  --page-inset: 16px;
  --page-card: color-mix(in srgb, var(--md-on-surface) 4%, transparent);
  min-width: 0;
  border-radius: var(--radius-xl);
  background: var(--md-surface-container-low);
  overflow: hidden;
}

.head {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 12px 12px 10px 16px;
  border: 0;
  background: none;
  color: var(--md-on-surface);
  font-family: inherit;
  text-align: left;
  cursor: pointer;

  &:hover .material-symbols-rounded { transform: translateX(2px); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
  .material-symbols-rounded { color: var(--md-on-surface-variant); font-size: 20px; transition: transform 200ms var(--spring-soft); }
}

.title { min-width: 0; overflow: hidden; font-size: var(--fs-15); font-weight: 650; text-overflow: ellipsis; white-space: nowrap; }
.from { flex: 1; min-width: 0; overflow: hidden; color: var(--md-on-surface-variant); font-size: var(--fs-12); text-overflow: ellipsis; white-space: nowrap; }

/* 太高的截断，完整的点标题去看 */
.content { max-height: 480px; padding: 0 16px 16px; overflow: hidden; }
</style>
