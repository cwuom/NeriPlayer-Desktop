<script setup lang="ts">
import { computed } from 'vue'
import { storeToRefs } from 'pinia'
import { useI18n } from 'vue-i18n'
import { useAuthStore } from '@/stores/auth'
import { useServerStore } from '@/stores/server'
import { useSettingsStore } from '@/stores/settings'

// 播放记录同步开关跟账号放在一起（对齐 Android SettingsPlayHistorySyncCard）；
// 未登录的平台、没有服务器时不能开启，避免以为已经开始同步；登出前开着的仍可以关掉，免得重新登录后自动恢复上报
const { t } = useI18n()
const auth = useAuthStore()
const servers = useServerStore()
const { neteasePlayHistorySyncEnabled, biliPlayHistorySyncEnabled, serverPlayHistorySyncEnabled } = storeToRefs(useSettingsStore())

const switches = computed(() => [
  {
    key: 'netease',
    title: t('settings.play_history_sync_netease'),
    desc: t('settings.play_history_sync_netease_desc'),
    iconSvg: '/icons/ic_netease.svg',
    available: auth.netease.loggedIn,
    unavailableHint: t('settings.play_history_sync_sign_in_required'),
    model: neteasePlayHistorySyncEnabled,
  },
  {
    key: 'bilibili',
    title: t('settings.play_history_sync_bili'),
    desc: t('settings.play_history_sync_bili_desc'),
    iconSvg: '/icons/ic_bilibili.svg',
    available: auth.bilibili.loggedIn,
    unavailableHint: t('settings.play_history_sync_sign_in_required'),
    model: biliPlayHistorySyncEnabled,
  },
  {
    key: 'server',
    title: t('settings.play_history_sync_server'),
    desc: t('settings.play_history_sync_server_desc'),
    iconSvg: '',
    available: servers.hasServers,
    unavailableHint: t('settings.play_history_sync_server_required'),
    model: serverPlayHistorySyncEnabled,
  },
])
</script>

<template>
  <div class="section-label">{{ t('settings.play_history_sync_title') }}</div>
  <p class="play-history-intro">{{ t('settings.play_history_sync_desc') }}</p>
  <div v-for="item in switches" :key="item.key" class="setting-card">
    <div class="setting-icon-wrap">
      <span v-if="!item.iconSvg" class="material-symbols-rounded">dns</span>
      <span v-else class="platform-icon" :style="{ maskImage: `url(${item.iconSvg})` }"></span>
    </div>
    <div class="setting-info">
      <div class="setting-title">{{ item.title }}</div>
      <div class="setting-desc">{{ item.available ? item.desc : item.unavailableHint }}</div>
    </div>
    <label class="m3-switch">
      <input v-model="item.model.value" type="checkbox" :disabled="!item.available && !item.model.value" :aria-label="item.title" />
      <span class="track"><span class="thumb"></span></span>
    </label>
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;

@include primitives.platform-icon;

@include primitives.card-body;

@include primitives.card-text;

.play-history-intro {
  margin: -2px 4px 10px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-12);
  line-height: 1.5;
}
</style>
