<script setup lang="ts">
// 横着的一排装不下时的翻页按钮，鼠标没有横向滚轮也看得到后面的
import { useI18n } from 'vue-i18n'

defineProps<{ canPrev: boolean, canNext: boolean }>()
defineEmits<{ turn: [direction: 1 | -1] }>()
const { t } = useI18n()
</script>

<template>
  <div v-if="canPrev || canNext" class="shelf-nav">
    <button type="button" :disabled="!canPrev" :aria-label="t('home.previous_page')" @click="$emit('turn', -1)">
      <span class="material-symbols-rounded">chevron_left</span>
    </button>
    <button type="button" :disabled="!canNext" :aria-label="t('home.next_page')" @click="$emit('turn', 1)">
      <span class="material-symbols-rounded">chevron_right</span>
    </button>
  </div>
</template>

<style scoped lang="scss">
/* 上面没有标题时浮在这一排的两头，鼠标移上来才看得见 */
.shelf-nav {
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  left: 0;
  z-index: 1;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 4px;
  pointer-events: none;
}

button {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border: 0;
  border-radius: 50%;
  background: var(--md-surface-container-highest);
  box-shadow: var(--shadow-2);
  color: var(--page-ink);
  opacity: 0;
  pointer-events: auto;
  cursor: pointer;
  transition: opacity var(--duration-short) var(--ease-standard);

  &:disabled { visibility: hidden; }
  .material-symbols-rounded { font-size: 19px; }
}

:hover > .shelf-nav > button, button:focus-visible { opacity: 1; }

/* 上面是标题时和它排在同一行 */
.headed > * > .shelf-nav { top: auto; bottom: 100%; left: auto; padding-bottom: 6px; }

.headed > * > .shelf-nav > button {
  background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
  box-shadow: none;
  opacity: 1;

  &:disabled { visibility: visible; opacity: 0.35; cursor: default; }
  &:hover:not(:disabled) { background: color-mix(in srgb, var(--md-on-surface) 11%, transparent); }
}
</style>
