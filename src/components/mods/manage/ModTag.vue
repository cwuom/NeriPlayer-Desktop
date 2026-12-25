<script setup lang="ts">
defineProps<{ warning?: boolean }>()
</script>

<template>
  <span class="mod-tag" :class="{ warning }"><slot /></span>
</template>

<style scoped>
.mod-tag {
  display: inline-block;
  max-width: 100%;
  padding: 2px 7px;
  border-radius: 6px;
  background: color-mix(in srgb, var(--md-on-surface) 7%, transparent);
  color: var(--md-on-surface-variant);
  font-size: var(--fs-11);
  line-height: 1.5;
  overflow-wrap: anywhere;
}

.mod-tag.warning {
  background: color-mix(in srgb, var(--md-error) 14%, transparent);
  color: var(--md-error);
}
</style>
