<script setup lang="ts">
// 单独打开的一页，带返回按钮和标题
import { onBeforeUnmount, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import { providePage } from '@/components/mods/page/scene'
import type { ModPageTarget } from '@/modules/mods/types'
import { keepModPage, takeModPage } from '@/stores/mods/screen/pages'
import ModPageActions from './ModPageActions.vue'
import ModPageBody from './ModPageBody.vue'

/** `visit` 认得出是哪一次打开的：后退回来还是原来那一页，再点一次就是新的一页 */
const props = defineProps<{ visit: string, modId: string, target: ModPageTarget }>()
const { t } = useI18n()
const router = useRouter()

const page = takeModPage(props.visit, { modId: props.modId, target: props.target })
providePage(page)

/** 从地址直接进来时没有上一页 */
function back() {
  if ((history.state as { back?: unknown } | null)?.back) router.back()
  else void router.replace({ name: 'home' })
}
// 脚本要求关掉这一页
watch(() => page.state.value.finished, finished => { if (finished) back() }, { immediate: true })

onBeforeUnmount(() => {
  if (page.state.value.finished) page.close()
  else keepModPage(props.visit, page)
})
</script>

<template>
  <div class="detail-view mod-page" :style="{ '--page-inset': `${page.inset}px` }">
    <header class="detail-header" data-tauri-drag-region>
      <button type="button" class="back-btn" :aria-label="t('common.back')" @click="back">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
      <h1 class="title" data-tauri-drag-region>{{ page.state.value.title }}</h1>
      <ModPageActions />
    </header>
    <div class="body"><ModPageBody /></div>
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss';

.mod-page { --detail-gutter: 12px; --page-sticky-top: var(--titlebar-height, 48px); }

.title {
  flex: 1;
  min-width: 0;
  margin: 0;
  overflow: hidden;
  font-size: var(--fs-title);
  font-weight: 700;
  letter-spacing: var(--tracking-title);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.body { max-width: 1040px; padding: 0 var(--page-inset); }
</style>
