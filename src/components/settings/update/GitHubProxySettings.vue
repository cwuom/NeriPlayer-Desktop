<script setup lang="ts">
// 关于分区里的「GitHub 代理」：开关和自定义地址，只影响检查和下载应用更新
import { computed, ref } from 'vue'
import { I18nT, useI18n } from 'vue-i18n'
import { useGitHubProxyStore } from '@/stores/update/githubProxy'
import { BUILT_IN_PROXIES, parseProxyAddress } from '@/modules/update/githubProxy'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import M3Input from '@/components/ui/M3Input.vue'
import SettingReveal from '../content/SettingReveal.vue'
import GitHubProxyNotice from './GitHubProxyNotice.vue'

const { t } = useI18n()
const proxy = useGitHubProxyStore()

const askOpen = ref(false)
const addressOpen = ref(false)
const custom = ref(false)
const draft = ref('')

/** 整理好的地址，空串为自动选择；填得不对时为 null */
const pending = computed(() => custom.value ? parseProxyAddress(draft.value) : '')
const invalid = computed(() => custom.value && !!draft.value.trim() && pending.value === null)
const addressText = computed(() => proxy.address
  || t('settings.github_proxy_automatic_hosts', { hosts: proxy.hosts.join(', ') }))

function toggle(event: Event) {
  const input = event.target as HTMLInputElement
  if (!input.checked) {
    proxy.setEnabled(false)
    return
  }
  // 说明看完并同意之前开关不能动
  input.checked = false
  askOpen.value = true
}

function enable() {
  proxy.setEnabled(true)
  askOpen.value = false
}

function editAddress() {
  custom.value = proxy.address !== ''
  draft.value = proxy.address
  addressOpen.value = true
}

function saveAddress() {
  if (pending.value === null) return
  proxy.setAddress(pending.value)
  addressOpen.value = false
}
</script>

<template>
  <div class="setting-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">alt_route</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ t('settings.github_proxy') }}</div>
      <div class="setting-desc">{{ t('settings.github_proxy_desc') }}</div>
    </div>
    <label class="m3-switch">
      <input type="checkbox" :checked="proxy.enabled" :aria-label="t('settings.github_proxy')" @change="toggle" />
      <span class="track"><span class="thumb"><span v-if="proxy.enabled" class="material-symbols-rounded" style="font-size: 14px">check</span></span></span>
    </label>
  </div>
  <SettingReveal :show="proxy.enabled">
    <button type="button" class="setting-card sub-card address-row" @click="editAddress">
      <span class="setting-info">
        <span class="setting-title">{{ t('settings.github_proxy_address') }}</span>
        <span class="setting-desc">{{ addressText }}</span>
      </span>
      <span class="material-symbols-rounded address-edit" aria-hidden="true">edit</span>
    </button>
  </SettingReveal>

  <M3Dialog
    v-model:open="askOpen"
    :title="t('update.proxy_title')"
    icon="alt_route"
    :confirm-text="t('update.proxy_enable')"
    @confirm="enable"
  >
    <GitHubProxyNotice />
  </M3Dialog>

  <M3Dialog
    v-model:open="addressOpen"
    :title="t('settings.github_proxy_address')"
    icon="alt_route"
    :confirm-disabled="pending === null"
    @confirm="saveAddress"
  >
    <div class="address-form">
      <div class="address-choices" role="radiogroup" :aria-label="t('settings.github_proxy_address')">
        <button type="button" role="radio" class="m3-chip" :class="{ active: !custom }" :aria-checked="!custom" @click="custom = false">
          {{ t('settings.github_proxy_automatic') }}
        </button>
        <button type="button" role="radio" class="m3-chip" :class="{ active: custom }" :aria-checked="custom" @click="custom = true">
          {{ t('settings.github_proxy_custom') }}
        </button>
      </div>
      <M3Input v-if="custom" v-model="draft" :label="t('settings.github_proxy_address')" :placeholder="BUILT_IN_PROXIES[0]" autocomplete="off" @enter="saveAddress" />
      <p v-if="invalid" class="address-hint invalid" role="alert">{{ t('settings.github_proxy_invalid') }}</p>
      <I18nT keypath="settings.github_proxy_hint" tag="p" scope="global" class="address-hint">
        <template #example><span class="example">{{ BUILT_IN_PROXIES[0] }}</span></template>
      </I18nT>
    </div>
  </M3Dialog>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;
@include primitives.collapsible;
@include primitives.chip;

.address-row {
  width: 100%;
  border: 0;
  font: inherit;
  color: inherit;
  text-align: left;
  cursor: pointer;

  .setting-title,
  .setting-desc { display: block; }

  .setting-desc { word-break: break-word; }

  &:focus-visible {
    outline: 2px solid var(--md-primary);
    outline-offset: 2px;
  }
}

.address-edit {
  font-size: 20px;
  color: var(--md-on-surface-variant);
}

.address-form {
  display: flex;
  flex-direction: column;
  gap: 12px;
  white-space: normal;
}

.address-choices {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.address-hint {
  margin: 0;
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);

  &.invalid { color: var(--md-error); }
}

/* 示例地址整段换行，不在连字符处断开 */
.example { white-space: nowrap; }
</style>
