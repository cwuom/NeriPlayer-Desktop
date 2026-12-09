<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useToastStore } from '@/stores/toast'
import { getHighRefreshStatus, setHighRefreshEnabled, type HighRefreshStatus } from '@/modules/settings/highRefreshRate'
import { isLinuxPlatform } from '@/modules/shortcuts/platform'
import { createLogger } from '@/utils/logger'

const log = createLogger('settings-view')
const { t } = useI18n()
const toast = useToastStore()

const status = ref<HighRefreshStatus | null>(null)
const busy = ref(false)

const enabled = computed(() => status.value?.saved === true)
const restartPending = computed(() => !!status.value && status.value.saved !== status.value.active)

async function load() {
  try {
    status.value = await getHighRefreshStatus()
  } catch (error) {
    log.error('Failed to read high refresh rate status:', error)
  }
}

async function apply(on: boolean, restart: boolean) {
  if (busy.value) return
  busy.value = true
  try {
    status.value = await setHighRefreshEnabled(on, restart)
  } catch (error) {
    log.error('Failed to change high refresh rate:', error)
    toast.error(t('settings.high_refresh_rate_failed'))
  } finally {
    busy.value = false
  }
}

function onToggle(event: Event) {
  const input = event.target as HTMLInputElement
  // 保存失败时 status 不变，Vue 不会重写 checked，要手动拨回保存的值
  void apply(input.checked, false).finally(() => { input.checked = enabled.value })
}

function restartNow() {
  void apply(enabled.value, true)
}

onMounted(() => {
  if (isLinuxPlatform) void load()
})
</script>

<template>
  <div v-if="isLinuxPlatform" id="settings-high-refresh-rate" class="setting-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">display_settings</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ t('settings.high_refresh_rate') }}</div>
      <div class="setting-desc">{{ t('settings.high_refresh_rate_desc') }}</div>
      <Transition name="fade">
        <div v-if="restartPending" class="high-refresh-restart-row">
          <span class="setting-desc high-refresh-restart-hint">{{ t('settings.graphics_compat_restart_hint') }}</span>
          <button class="m3-chip sm" type="button" :disabled="busy" @click="restartNow">
            {{ t('settings.graphics_compat_restart') }}
          </button>
        </div>
      </Transition>
    </div>
    <label class="m3-switch">
      <input
        type="checkbox"
        :checked="enabled"
        :disabled="busy || !status"
        :aria-label="t('settings.high_refresh_rate')"
        @change="onToggle"
      />
      <span class="track"><span class="thumb"><span v-if="enabled" class="material-symbols-rounded" style="font-size: 14px">check</span></span></span>
    </label>
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;
@include primitives.chip;

.high-refresh-restart-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 10px;
  margin-top: 6px;
}

.high-refresh-restart-hint {
  margin-top: 0;
  color: var(--md-primary);
}

.m3-chip:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
</style>
