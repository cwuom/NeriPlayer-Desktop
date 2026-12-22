<script setup lang="ts">
// 自动切到兼容渲染（上次启动没出界面）或按住 Shift 启动后，说明一次发生了什么、怎么改回去
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { takeGraphicsNotice, type GraphicsNotice } from '@/modules/settings/graphicsMode'

const { t } = useI18n()
const router = useRouter()
const notice = ref<GraphicsNotice | null>(null)

const open = computed({
  get: () => notice.value !== null,
  set: (value: boolean) => { if (!value) notice.value = null },
})
const body = computed(() => (notice.value === 'shiftKey'
  ? t('settings.graphics_notice_shift_body')
  : t('settings.graphics_notice_recovery_body')))

function openSettings() {
  notice.value = null
  void router.push({ name: 'settings', query: { section: 'performance', focus: 'graphics-mode', at: String(Date.now()) } })
}

// 只有 Windows 后端会留下提示，其他平台读到的总是空
onMounted(async () => {
  notice.value = await takeGraphicsNotice()
})
</script>

<template>
  <M3Dialog
    v-model:open="open"
    icon="developer_board"
    :title="t('settings.graphics_notice_title')"
    :cancel-text="t('settings.graphics_notice_ack')"
    :confirm-text="t('settings.graphics_notice_open_settings')"
    @cancel="open = false"
    @confirm="openSettings"
  >{{ body }}</M3Dialog>
</template>
