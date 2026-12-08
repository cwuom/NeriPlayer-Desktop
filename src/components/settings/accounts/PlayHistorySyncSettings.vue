<script setup lang="ts">
import { computed } from 'vue'
import { storeToRefs } from 'pinia'
import { useI18n } from 'vue-i18n'
import { useAuthStore } from '@/stores/auth'
import { useSettingsStore } from '@/stores/settings'

// 播放记录同步开关跟账号放在一起（对齐 Android SettingsPlayHistorySyncCard）；
// 未登录的平台不能开启，避免以为已经开始同步；登出前开着的仍可以关掉，免得重新登录后自动恢复上报
const { t } = useI18n()
const auth = useAuthStore()
const { neteasePlayHistorySyncEnabled, biliPlayHistorySyncEnabled } = storeToRefs(useSettingsStore())

const switches = computed(() => [
  {
    key: 'netease',
    title: t('settings.play_history_sync_netease'),
    desc: t('settings.play_history_sync_netease_desc'),
    iconSvg: '/icons/ic_netease.svg',
    signedIn: auth.netease.loggedIn,
    model: neteasePlayHistorySyncEnabled,
  },
  {
    key: 'bilibili',
    title: t('settings.play_history_sync_bili'),
    desc: t('settings.play_history_sync_bili_desc'),
    iconSvg: '/icons/ic_bilibili.svg',
    signedIn: auth.bilibili.loggedIn,
    model: biliPlayHistorySyncEnabled,
  },
])
</script>

<template>
  <div class="section-label">{{ t('settings.play_history_sync_title') }}</div>
  <p class="play-history-intro">{{ t('settings.play_history_sync_desc') }}</p>
  <div v-for="item in switches" :key="item.key" class="setting-card">
    <div class="setting-icon-wrap">
      <span class="platform-icon" :style="{ maskImage: `url(${item.iconSvg})` }"></span>
    </div>
    <div class="setting-info">
      <div class="setting-title">{{ item.title }}</div>
      <div class="setting-desc">{{ item.signedIn ? item.desc : t('settings.play_history_sync_sign_in_required') }}</div>
    </div>
    <label class="m3-switch">
      <input v-model="item.model.value" type="checkbox" :disabled="!item.signedIn && !item.model.value" :aria-label="item.title" />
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
