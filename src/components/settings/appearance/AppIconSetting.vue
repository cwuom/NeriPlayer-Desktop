<script setup lang="ts">
import { computed } from 'vue'
import { storeToRefs } from 'pinia'
import { useI18n } from 'vue-i18n'
import { useSettingsStore } from '@/stores/settings'
import { APP_ICONS, appIconUrl } from '@/modules/settings/appIcon'
import { isMacPlatform, isWindowsPlatform } from '@/modules/shortcuts/platform'

// 应用图标：点一下就换，不需要重启。能换到哪些地方由系统决定，说明按平台写
const { t } = useI18n()
const { appIcon } = storeToRefs(useSettingsStore())

const note = computed(() => {
  if (isMacPlatform) return t('settings.app_icon_note_mac')
  return isWindowsPlatform ? t('settings.app_icon_note_windows') : t('settings.app_icon_note_linux')
})
</script>

<template>
  <div class="setting-card setting-card--stack">
    <div class="card-heading">
      <div class="setting-icon-wrap"><span class="material-symbols-rounded">apps</span></div>
      <div class="setting-info">
        <div class="setting-title">{{ t('settings.app_icon') }}</div>
        <div class="setting-desc">{{ t(`settings.app_icon_${appIcon}_desc`) }}</div>
      </div>
    </div>
    <div class="icon-grid" role="radiogroup" :aria-label="t('settings.app_icon')">
      <button
        v-for="icon in APP_ICONS"
        :key="icon"
        type="button"
        class="icon-option"
        :class="{ selected: appIcon === icon }"
        role="radio"
        :aria-checked="appIcon === icon"
        :title="t(`settings.app_icon_${icon}_desc`)"
        @click="appIcon = icon"
      >
        <img :src="appIconUrl(icon)" alt="" draggable="false" />
        <span>{{ t(`settings.app_icon_${icon}`) }}</span>
      </button>
    </div>
    <p class="icon-note">{{ note }}</p>
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;

.setting-card--stack {
  flex-direction: column;
  align-items: stretch;
  gap: 14px;
}

.card-heading {
  display: flex;
  align-items: center;
  gap: 14px;
}

.icon-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(84px, 1fr));
  gap: 6px;
  padding-left: 42px;
}

.icon-option {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 10px 4px 8px;
  border-radius: 14px;
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
  cursor: pointer;
  transition: background var(--duration-short);

  img {
    width: 52px;
    height: 52px;
    transition: transform var(--duration-short) var(--ease-standard);
  }

  &:hover { background: color-mix(in srgb, var(--md-on-surface) 6%, transparent); }
  &:active img { transform: scale(0.94); }

  &.selected {
    background: color-mix(in srgb, var(--md-primary) 14%, transparent);
    color: var(--md-on-surface);
    font-weight: 600;
  }
}

.icon-note {
  margin: 0;
  padding-left: 50px;
  font-size: var(--fs-12);
  line-height: 1.5;
  color: var(--md-on-surface-variant);
}
</style>
