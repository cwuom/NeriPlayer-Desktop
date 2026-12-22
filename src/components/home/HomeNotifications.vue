<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import HomePanel from './HomePanel.vue'
import { useToastStore } from '@/stores/toast'

const open = defineModel<boolean>('open', { required: true })
const toast = useToastStore()
const { t } = useI18n()

const ICONS: Record<string, string> = { success: 'check_circle', error: 'error' }

function formatTime(timestamp: number): string {
  const diff = Date.now() - timestamp
  if (diff < 60_000) return t('recent.just_now')
  if (diff < 3_600_000) return t('recent.minutes_ago', { count: Math.floor(diff / 60_000) })
  if (diff < 86_400_000) return t('recent.hours_ago', { count: Math.floor(diff / 3_600_000) })
  return t('recent.days_ago', { count: Math.floor(diff / 86_400_000) })
}
</script>

<template>
  <HomePanel v-model:open="open" :title="t('home.notifications')">
    <template #actions>
      <button v-if="toast.history.length" type="button" class="notif-clear" @click="toast.clearHistory()">{{ t('home.clear_all') }}</button>
    </template>
    <p v-if="!toast.history.length" class="notif-empty">{{ t('home.no_notifications') }}</p>
    <div v-for="notif in toast.history" :key="notif.id" class="notif-item" :class="{ unread: !notif.read }">
      <span class="material-symbols-rounded notif-icon" :class="notif.type" aria-hidden="true">{{ ICONS[notif.type] ?? 'info' }}</span>
      <div class="notif-content">
        <div class="notif-text">{{ notif.text }}</div>
        <div class="notif-time">{{ formatTime(notif.timestamp) }}</div>
      </div>
    </div>
  </HomePanel>
</template>

<style scoped lang="scss">
.notif-clear {
  height: 26px;
  padding: 0 8px;
  border-radius: var(--radius-sm);
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
  transition: background var(--duration-short), color var(--duration-short);
  &:hover { background: var(--state-hover); color: var(--md-error); }
}

.notif-empty {
  padding: 36px 0;
  font-size: var(--fs-13);
  text-align: center;
  color: var(--md-on-surface-variant);
}

.notif-item {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 8px;
  border-radius: var(--radius-sm);
  transition: background var(--duration-short);

  &:hover { background: var(--state-hover); }
  &.unread { background: color-mix(in srgb, var(--md-primary) 7%, transparent); }
}

.notif-icon {
  flex-shrink: 0;
  margin-top: 1px;
  font-size: 18px;
  color: var(--md-primary);
  &.success { color: #66bb6a; }
  &.error { color: #ef5350; }
}

.notif-content { flex: 1; min-width: 0; }
.notif-text { font-size: var(--fs-13); line-height: 1.4; word-break: break-word; }
.notif-time { margin-top: 2px; font-size: var(--fs-11); color: var(--md-on-surface-variant); }
</style>
