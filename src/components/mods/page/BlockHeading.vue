<script setup lang="ts">
// 分区标题。能点的整行都能点，右边另外可以有一个按钮
import type { HeadingBlock } from '@/modules/mods/page/model'
import PageButtonView from './PageButtonView.vue'
import { usePageScene } from './scene'

defineProps<{ block: HeadingBlock }>()
const { page } = usePageScene()
</script>

<template>
  <header class="page-heading">
    <component :is="block.action ? 'button' : 'div'" class="words" :type="block.action ? 'button' : undefined" @click="block.action && page.act(block.action)">
      <h2 class="title">{{ block.text }}<span v-if="block.action" class="material-symbols-rounded" aria-hidden="true">chevron_right</span></h2>
      <p v-if="block.detail" class="detail">{{ block.detail }}</p>
    </component>
    <PageButtonView v-if="block.button" :button="{ ...block.button, style: 'text' }" />
  </header>
</template>

<style scoped lang="scss">
.page-heading { display: flex; align-items: center; justify-content: space-between; gap: 12px; }

.words {
  min-width: 0;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font-family: inherit;
  text-align: left;
}

button.words { cursor: pointer; }
button.words:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 4px; border-radius: 4px; }

.title {
  display: flex;
  align-items: center;
  margin: 0;
  font-size: var(--fs-title);
  font-weight: 700;
  line-height: 1.35;
  letter-spacing: var(--tracking-title);
  overflow-wrap: anywhere;

  .material-symbols-rounded { font-size: 20px; color: var(--page-ink-soft); }
}

.detail { margin: 2px 0 0; color: var(--page-ink-soft); font-size: var(--fs-12); overflow-wrap: anywhere; }
</style>
