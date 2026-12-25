<script setup lang="ts">
defineProps<{ strong?: boolean, danger?: boolean, disabled?: boolean }>()
defineEmits<{ click: [] }>()
</script>

<template>
  <button type="button" class="mod-button" :class="{ strong, danger }" :disabled="disabled" @click="$emit('click')"><slot /></button>
</template>

<style scoped lang="scss">
.mod-button {
  flex-shrink: 0;
  min-height: 34px;
  padding: 0 16px;
  border: 0;
  border-radius: var(--radius-full);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface);
  font-family: inherit;
  font-size: var(--fs-13);
  font-weight: 600;
  white-space: nowrap;
  cursor: pointer;
  transition: filter var(--duration-short), background var(--duration-short);

  &:hover:not(:disabled) { background: color-mix(in srgb, var(--md-on-surface) 6%, var(--md-surface-container-high)); }
  &:disabled { opacity: 0.45; cursor: default; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }

  &.strong { background: var(--md-primary); color: var(--md-on-primary); }
  &.strong:hover:not(:disabled) { background: var(--md-primary); filter: brightness(1.06); }
  &.danger { color: var(--md-error); }
}
</style>
