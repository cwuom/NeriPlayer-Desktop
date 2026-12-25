<script setup lang="ts">
defineProps<{ title: string, note?: string }>()
</script>

<template>
  <div class="mod-section-title">
    <h3>{{ title }}</h3>
    <p v-if="note">{{ note }}</p>
  </div>
</template>

<style scoped>
.mod-section-title {
  margin: 28px 0 10px;
  padding: 0 6px;
  color: var(--md-on-surface-variant);
}

.mod-section-title:first-child { margin-top: 0; }

h3 {
  margin: 0;
  font-size: var(--fs-13);
  font-weight: 600;
}

p {
  margin: 4px 0 0;
  font-size: var(--fs-12);
  line-height: 1.5;
}
</style>
