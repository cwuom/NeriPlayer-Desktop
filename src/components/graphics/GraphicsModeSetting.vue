<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useToastStore } from '@/stores/toast'
import {
  getGraphicsStatus,
  graphicsOriginHintKey,
  graphicsRestartPending,
  setGraphicsMode,
  type GraphicsStatus,
} from '@/modules/settings/graphicsMode'
import { createLogger } from '@/utils/logger'

const log = createLogger('settings-view')
const { t } = useI18n()
const toast = useToastStore()

const status = ref<GraphicsStatus | null>(null)
const busy = ref(false)

const enabled = computed(() => status.value?.savedMode === 'compatibility')
const restartPending = computed(() => (status.value ? graphicsRestartPending(status.value) : false))
const hintKey = computed(() => (status.value ? graphicsOriginHintKey(status.value) : null))

async function load() {
  try {
    status.value = await getGraphicsStatus()
  } catch (error) {
    log.error('Failed to read graphics mode:', error)
  }
}

async function apply(compatibility: boolean, restart: boolean) {
  if (busy.value) return
  busy.value = true
  try {
    status.value = await setGraphicsMode(compatibility ? 'compatibility' : 'auto', restart)
  } catch (error) {
    log.error('Failed to change graphics mode:', error)
    toast.error(t('settings.graphics_compat_failed'))
  } finally {
    busy.value = false
  }
}

function onToggle(event: Event) {
  void apply((event.target as HTMLInputElement).checked, false)
}

function restartNow() {
  void apply(enabled.value, true)
}

onMounted(load)
</script>

<template>
  <div v-if="status?.supported" id="settings-graphics-mode" class="setting-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">developer_board</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ t('settings.graphics_compat_mode') }}</div>
      <div class="setting-desc">{{ t('settings.graphics_compat_mode_desc') }}</div>
      <div v-if="hintKey" class="setting-desc">{{ t(hintKey) }}</div>
      <div v-if="restartPending" class="graphics-restart-row">
        <span class="setting-desc graphics-restart-hint">{{ t('settings.graphics_compat_restart_hint') }}</span>
        <button class="m3-chip sm" type="button" :disabled="busy" @click="restartNow">
          {{ t('settings.graphics_compat_restart') }}
        </button>
      </div>
    </div>
    <label class="m3-switch">
      <input
        type="checkbox"
        :checked="enabled"
        :disabled="busy"
        :aria-label="t('settings.graphics_compat_mode')"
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

.graphics-restart-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 10px;
  margin-top: 6px;
}

.graphics-restart-hint {
  margin-top: 0;
  color: var(--md-primary);
}

.m3-chip:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
</style>
