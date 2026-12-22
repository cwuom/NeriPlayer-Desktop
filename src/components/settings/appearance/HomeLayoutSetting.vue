<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import HomeLayoutEditor from '@/components/home/HomeLayoutEditor.vue'

// 设置页「首页栏目」（对齐 Android SettingsPersonalizationHomeCard）
const { t } = useI18n()
</script>

<template>
  <div class="setting-card home-layout-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">dashboard_customize</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ t('settings.home_layout') }}</div>
      <div class="setting-desc">{{ t('settings.home_layout_desc') }}</div>
    </div>
    <HomeLayoutEditor class="home-layout-body" />
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;

.home-layout-card { flex-wrap: wrap; align-items: center; }
.home-layout-body { flex-basis: 100%; margin-left: 50px; }
@media (max-width: 640px) { .home-layout-body { margin-left: 0; } }
</style>
