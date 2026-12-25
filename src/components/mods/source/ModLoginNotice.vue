<script setup lang="ts">
// 登录过期了在哪一页都提醒，还没登录的只在媒体库提醒
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import type { ModSourceEntry } from '@/stores/mods/sources'

const props = defineProps<{ entry: ModSourceEntry, library?: boolean }>()
const { t } = useI18n()
const router = useRouter()
const openSettings = () => router.push({ name: 'settings', query: { section: 'mods', mod: props.entry.modId } })
</script>

<template>
  <div v-if="entry.login === 'expired' || (library && entry.login === 'missing')" class="server-notice mod-login" role="status">
    <span class="material-symbols-rounded">account_circle</span>
    <span>{{ entry.login === 'expired' ? t('mods.account_expired', [entry.account ?? entry.name]) : t('mods.login_title', [entry.name]) }}</span>
    <button type="button" class="server-pill-btn primary" @click="openSettings">
      {{ t(entry.login === 'expired' ? 'mods.login_again' : 'mods.login') }}
    </button>
  </div>
</template>

<style scoped lang="scss">
@use '../../server/serverPane.scss' as pane;

@include pane.controls;
@include pane.states;

.mod-login {
  padding: 8px 12px;
  border-radius: var(--radius-lg);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface);

  > span:nth-child(2) { flex: 1; min-width: 0; }
}
</style>
