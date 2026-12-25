<script setup lang="ts">
import type { ButtonsBlock } from '@/modules/mods/page/model'
import PageButtonView from './PageButtonView.vue'

defineProps<{ block: ButtonsBlock }>()
</script>

<template>
  <div class="page-buttons">
    <PageButtonView v-for="(button, index) in block.items" :key="index" :button="button" />
  </div>
</template>

<style scoped>
.page-buttons { display: flex; flex-wrap: wrap; gap: 10px; }
</style>
