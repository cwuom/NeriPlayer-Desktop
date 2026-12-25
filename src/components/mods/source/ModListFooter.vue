<script setup lang="ts">
// 列表末尾：没取到、还有下一页、正在取，或者什么也没有
import { onBeforeUnmount, useTemplateRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { failureText, tellText } from '@/modules/mods/manage/failureText'

const props = defineProps<{
  loading: boolean
  error: unknown
  hasMore: boolean
  hasContent: boolean
  /** 什么也没有时说的话 */
  empty: string
  emptyIcon?: string
}>()
const emit = defineEmits<{ more: [], retry: [] }>()
const { t } = useI18n()

const sentinel = useTemplateRef<HTMLElement>('sentinel')
let observer: IntersectionObserver | null = null
// 取完一页哨兵可能还在范围里，位置没有跨过边界就不会再次回调，所以每取完一次都重新观察
watch([sentinel, () => props.loading], ([element, loading]) => {
  observer?.disconnect()
  observer = null
  if (!element || loading) return
  observer = new IntersectionObserver((entries) => {
    if (entries.some(entry => entry.isIntersecting)) emit('more')
  }, { rootMargin: '600px 0px' })
  observer.observe(element)
}, { flush: 'post' })
onBeforeUnmount(() => observer?.disconnect())
</script>

<template>
  <div v-if="error && hasContent" class="server-notice failed" role="status">
    <span class="material-symbols-rounded">error</span>
    <span>{{ tellText(t, failureText(error, 'mods.browse_failed')) }}</span>
    <button type="button" class="server-pill-btn" @click="emit('retry')">{{ t('player.retry') }}</button>
  </div>
  <div v-else-if="error" class="server-state">
    <span class="material-symbols-rounded">cloud_off</span>
    <p class="server-state-title">{{ tellText(t, failureText(error, 'mods.browse_failed')) }}</p>
    <button type="button" class="server-pill-btn" @click="emit('retry')">{{ t('player.retry') }}</button>
  </div>
  <div v-else-if="hasMore" ref="sentinel" class="mod-more">
    <span v-if="loading" class="material-symbols-rounded server-spin">progress_activity</span>
  </div>
  <div v-else-if="!hasContent" class="server-state">
    <span v-if="loading" class="material-symbols-rounded server-spin">progress_activity</span>
    <template v-else>
      <span class="material-symbols-rounded">{{ emptyIcon ?? 'library_music' }}</span>
      <p class="server-state-title">{{ empty }}</p>
    </template>
  </div>
</template>

<style scoped lang="scss">
@use '../../server/serverPane.scss' as pane;

@include pane.controls;
@include pane.states;

.mod-more {
  display: flex;
  justify-content: center;
  min-height: 40px;
  padding: 12px 0;
  color: var(--md-on-surface-variant);
}
</style>
