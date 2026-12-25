<script setup lang="ts">
// 列表的最后：快看到时去取下一页，没取到时停下来等用户重试
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import type { PagePaging } from '@/modules/mods/page/model'
import { usePageScene } from './scene'

const props = defineProps<{ blockKey: string, paging: PagePaging, sideways?: boolean }>()
const { t } = useI18n()
const { page } = usePageScene()
const element = ref<HTMLElement | null>(null)
let observer: IntersectionObserver | null = null

/** 离末尾还有这么远就先去取 */
const AHEAD = '600px'

function watchEnd() {
  observer?.disconnect()
  if (!element.value || props.paging.failed) return
  observer = new IntersectionObserver((entries) => {
    if (entries.some(entry => entry.isIntersecting)) page.more(props.blockKey)
  }, { rootMargin: AHEAD })
  observer.observe(element.value)
}

onMounted(watchEnd)
// 又多了一页以后末尾可能还看得见，位置没有跨过边界就不会再回调，重新看一次
watch(() => props.paging, watchEnd, { flush: 'post' })
onBeforeUnmount(() => observer?.disconnect())
</script>

<template>
  <div ref="element" class="page-more" :class="{ sideways }" role="status">
    <template v-if="paging.failed">
      <span>{{ t('mods.page_more_failed') }}</span>
      <button type="button" @click="page.more(blockKey)">{{ t('player.retry') }}</button>
    </template>
    <span v-else class="ring" :aria-label="t('common.loading')" />
  </div>
</template>

<style scoped lang="scss">
.page-more {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  min-height: 48px;
  padding: 8px 16px;
  color: var(--page-ink-soft);
  font-size: var(--fs-13);

  button {
    padding: 4px 10px;
    border: 0;
    border-radius: var(--radius-full);
    background: none;
    color: var(--md-primary);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }
}

.sideways { flex-direction: column; min-width: 96px; }

.ring {
  width: 20px;
  height: 20px;
  border: 2px solid var(--md-primary);
  border-top-color: transparent;
  border-radius: 50%;
  animation: more-ring 0.9s linear infinite;
}

@keyframes more-ring { to { transform: rotate(360deg); } }
</style>
