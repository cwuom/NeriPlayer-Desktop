<script setup lang="ts">
// 设置页桌面歌词分区里的「允许其他软件读取歌词」
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import SettingReveal from '../content/SettingReveal.vue'
import { useLyricsApiSetting } from './useLyricsApiSetting'

const { t } = useI18n()
const {
  enabled, port, portRange, portInvalid, running, status, statusText, confirmingReset, resetting,
  changePort, copyAddress, copyToken, resetToken,
} = useLyricsApiSetting()
</script>

<template>
  <div class="setting-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">api</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ t('lyrics_api.title') }}</div>
      <div class="setting-desc">{{ t('lyrics_api.desc') }}</div>
    </div>
    <label class="m3-switch">
      <input v-model="enabled" type="checkbox" :aria-label="t('lyrics_api.title')" />
      <span class="track"><span class="thumb"><span v-if="enabled" class="material-symbols-rounded" style="font-size: 14px">check</span></span></span>
    </label>
  </div>

  <SettingReveal :show="enabled">
    <div class="setting-card sub-card">
      <div class="setting-info">
        <div class="setting-title">{{ t('lyrics_api.address') }}</div>
        <div class="setting-desc" role="status">
          <Transition name="lyrics-api-status" mode="out-in">
            <span :key="statusText" class="lyrics-api-status" :class="{ error: status.error && !running }">{{ statusText }}</span>
          </Transition>
        </div>
      </div>
      <button class="m3-chip sm" type="button" :disabled="!running" @click="copyAddress">{{ t('lyrics_api.copy_address') }}</button>
    </div>

    <div class="setting-card sub-card">
      <div class="setting-info">
        <div class="setting-title">{{ t('lyrics_api.port') }}</div>
        <div class="setting-desc">
          <Transition name="lyrics-api-status" mode="out-in">
            <span v-if="portInvalid" class="lyrics-api-status error" role="alert">{{ t('lyrics_api.port_invalid', portRange) }}</span>
            <span v-else class="lyrics-api-status">{{ t('lyrics_api.port_desc', portRange) }}</span>
          </Transition>
        </div>
      </div>
      <input class="lt-url-input lyrics-api-port" type="text" inputmode="numeric" maxlength="5" :value="port"
        :aria-label="t('lyrics_api.port')" :aria-invalid="portInvalid" @change="changePort($event.target as HTMLInputElement)" />
    </div>

    <div class="setting-card sub-card">
      <div class="setting-info">
        <div class="setting-title">{{ t('lyrics_api.token') }}</div>
        <div class="setting-desc">{{ t('lyrics_api.token_desc') }}</div>
      </div>
      <div class="chip-row">
        <button class="m3-chip sm" type="button" :disabled="resetting" @click="copyToken">{{ t('lyrics_api.copy_token') }}</button>
        <button class="m3-chip sm" type="button" :disabled="resetting" @click="confirmingReset = true">{{ t('lyrics_api.reset') }}</button>
      </div>
    </div>
  </SettingReveal>

  <M3Dialog v-model:open="confirmingReset" :title="t('lyrics_api.reset_title')" icon="key"
    :confirm-text="t('common.confirm')" @confirm="resetToken">
    <p class="lyrics-api-reset">{{ t('lyrics_api.reset_message') }}</p>
  </M3Dialog>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;
@include primitives.collapsible;
@include primitives.chip;
@include primitives.input-slider;

.chip-row { display: flex; flex-wrap: wrap; flex-shrink: 0; gap: 6px; }
.m3-chip:disabled { opacity: 0.45; cursor: not-allowed; }

.lyrics-api-status {
  display: inline-block;
  overflow-wrap: anywhere;
  &.error { color: var(--md-error); }
}
.lyrics-api-status-enter-active, .lyrics-api-status-leave-active { transition: opacity 120ms ease; }
.lyrics-api-status-enter-from, .lyrics-api-status-leave-to { opacity: 0; }

.lt-url-input.lyrics-api-port { width: 88px; }
.lyrics-api-reset { margin: 0; line-height: 1.6; }
</style>
