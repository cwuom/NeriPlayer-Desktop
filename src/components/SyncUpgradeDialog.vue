<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { useSyncStore } from '@/stores/sync'

// 自动同步可能在任何页面撞上旧格式的云端数据，对话框因此挂在应用根部而不是设置页
const { t } = useI18n()
const sync = useSyncStore()
const allDevicesUpdated = ref(false)
const provider = computed(() => sync.pendingProtocolUpgrade?.backend === 'github' ? 'GitHub' : 'WebDAV')

// 换成另一份确认（别的同步位置，或者云端内容变了）就要重新勾选
watch(() => sync.pendingProtocolUpgrade, () => { allDevicesUpdated.value = false })
</script>

<template>
  <M3Dialog
    :open="sync.pendingProtocolUpgrade !== null"
    icon="sync_lock"
    :title="t('settings.sync_upgrade_title')"
    :cancel-text="t('settings.sync_upgrade_later')"
    :confirm-text="t('settings.sync_upgrade_confirm')"
    :confirm-disabled="sync.isSyncing || !allDevicesUpdated"
    @cancel="sync.postponeProtocolUpgrade()"
    @confirm="sync.approveProtocolUpgrade(allDevicesUpdated)"
  >
    <p>{{ t('settings.sync_upgrade_message', { provider }) }}</p>
    <label class="upgrade-check">
      <input v-model="allDevicesUpdated" type="checkbox" :disabled="sync.isSyncing" />
      <span>{{ t('settings.sync_upgrade_all_devices') }}</span>
    </label>
    <p v-if="sync.upgradeError" class="upgrade-error" role="alert">{{ sync.upgradeError }}</p>
  </M3Dialog>
</template>

<style scoped lang="scss">
.upgrade-check {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  margin: 14px 0 0;
  color: var(--md-on-surface);
  cursor: pointer;

  input {
    margin-top: 3px;
    accent-color: var(--md-primary);
  }
}

.upgrade-error {
  margin-top: 12px;
  color: var(--md-error);
}
</style>
