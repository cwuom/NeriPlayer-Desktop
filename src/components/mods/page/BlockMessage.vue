<script setup lang="ts">
// 一条说明，或者没有内容时的占位
import { computed } from 'vue'
import ModIconView from '@/components/mods/ModIconView.vue'
import type { EmptyBlock, NoteBlock } from '@/modules/mods/page/model'
import PageButtonView from './PageButtonView.vue'

const props = defineProps<{ block: NoteBlock | EmptyBlock }>()
const SYMBOLS = { info: 'info', success: 'check_circle', warning: 'warning', error: 'error' }

const view = computed(() => {
  const { block } = props
  return block.type === 'note'
    ? { kind: 'note', tone: block.tone, symbol: SYMBOLS[block.tone], icon: null, title: block.title, text: block.text }
    : { kind: 'empty', tone: 'plain', symbol: 'inbox', icon: block.icon, title: block.title, text: block.detail }
})
</script>

<template>
  <div class="page-message" :class="[view.kind, view.tone]" :role="view.tone === 'error' ? 'alert' : undefined">
    <ModIconView v-if="view.icon" class="mark" :icon="view.icon" :size="40" />
    <span v-else class="mark material-symbols-rounded" aria-hidden="true">{{ view.symbol }}</span>
    <div class="words">
      <strong v-if="view.title" class="title">{{ view.title }}</strong>
      <p v-if="view.text" class="text">{{ view.text }}</p>
      <PageButtonView v-if="block.button" class="action" :button="view.kind === 'note' ? { ...block.button, style: 'text' } : block.button" />
    </div>
  </div>
</template>

<style scoped lang="scss">
.words { min-width: 0; overflow-wrap: anywhere; }
.title { display: block; font-size: var(--fs-14); font-weight: 650; }
.text { margin: 0; font-size: var(--fs-13); line-height: 1.55; white-space: pre-wrap; }
.title + .text { margin-top: 2px; }

.note {
  --tone: var(--md-primary);
  display: flex;
  gap: 12px;
  padding: 13px 16px;
  border-radius: var(--radius-lg);
  background: color-mix(in srgb, var(--tone) 12%, transparent);

  .mark { flex-shrink: 0; color: var(--tone); font-size: 21px; }
  .action { margin: 4px 0 -4px -10px; }
}

.success { --tone: hsl(140, 55%, 38%); }
.warning { --tone: hsl(42, 90%, 42%); }
.error { --tone: var(--md-error); }

.empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  padding: 36px 20px;
  text-align: center;

  .mark { color: var(--page-ink-soft); font-size: 40px; opacity: 0.7; }
  .text { color: var(--page-ink-soft); }
  .action { margin-top: 14px; }
}
</style>
