<script setup lang="ts">
// 详情页的加载、失败和空内容提示；已经有内容时刷新失败只在上方提示一行
import { useI18n } from 'vue-i18n'
import { serverErrorMessageKey } from '@/modules/server/errors'

defineProps<{ ready: boolean, empty: boolean, error: unknown, emptyText: string }>()
const emit = defineEmits<{ retry: [] }>()
const { t } = useI18n()
</script>

<template>
  <div v-if="error && !empty" class="server-notice failed" role="status">
    <span class="material-symbols-rounded">error</span>
    <span>{{ t(serverErrorMessageKey(error)) }}</span>
    <button type="button" class="server-pill-btn" @click="emit('retry')">{{ t('player.retry') }}</button>
  </div>
  <div v-else-if="error" class="server-state">
    <span class="material-symbols-rounded">cloud_off</span>
    <p class="server-state-title">{{ t(serverErrorMessageKey(error)) }}</p>
    <button type="button" class="server-pill-btn" @click="emit('retry')">{{ t('player.retry') }}</button>
  </div>
  <div v-else-if="!ready" class="server-state">
    <span class="material-symbols-rounded server-spin">progress_activity</span>
  </div>
  <div v-else-if="empty" class="server-state">
    <p class="server-state-title">{{ emptyText }}</p>
  </div>
</template>

<style scoped lang="scss">
@use './serverPane.scss' as pane;

@include pane.controls;
@include pane.states;
</style>
