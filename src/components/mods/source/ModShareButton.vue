<script setup lang="ts">
// 复制平台上的网址，和内置平台的“复制链接”一样
import { ref } from 'vue'
import { useI18n } from 'vue-i18n'
import type { ModTarget } from '@/modules/mods/source/collections'
import { linkOf } from '@/stores/mods/catalog'
import { useToastStore } from '@/stores/toast'
import { writeClipboardText } from '@/utils/clipboard'

const props = defineProps<{ target: ModTarget }>()
const { t } = useI18n()
const toast = useToastStore()
const asking = ref(false)

async function copy() {
  asking.value = true
  try {
    const url = await linkOf(props.target)
    if (!url) throw new Error('no link')
    await writeClipboardText(url)
    toast.success(t('player.copied'))
  } catch {
    toast.error(t('player.copy_failed'))
  } finally {
    asking.value = false
  }
}
</script>

<template>
  <button type="button" class="hero-icon-btn" :disabled="asking" :title="t('common.copy_link')" :aria-label="t('common.copy_link')" @click="copy">
    <span class="material-symbols-rounded">link</span>
  </button>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;
</style>
