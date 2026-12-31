<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

/** 本机数据读不出来：和「还没有歌单」分开，说明原因并可重试 */
const props = defineProps<{ error: string }>()
const emit = defineEmits<{ retry: [] }>()
const { t } = useI18n()

// 用过新版后退回旧版：后端拒绝打开更新版本的数据库
const reason = computed(() => t(props.error.includes('newer NeriPlayer build') ? 'library.load_failed_newer' : 'library.load_failed_reason'))
</script>

<template>
  <div class="load-failed" role="alert">
    <span class="material-symbols-rounded" aria-hidden="true">error</span>
    <p class="load-failed-title">{{ t('library.load_failed_title') }}</p>
    <p>{{ reason }}</p>
    <button type="button" class="load-failed-retry" @click="emit('retry')">{{ t('player.retry') }}</button>
  </div>
</template>

<style scoped lang="scss">
.load-failed {
  display: flex;
  flex-direction: column;
  align-items: center;
  padding: 24px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
  text-align: center;

  > .material-symbols-rounded { font-size: 40px; opacity: 0.5; margin-bottom: 12px; }
}

.load-failed-title {
  font-size: 16px;
  font-weight: 600;
  margin-bottom: 4px;
}

.load-failed-retry {
  margin-top: 12px;
  padding: 6px 18px;
  border: 1px solid var(--hairline);
  border-radius: var(--radius-full);
  background: transparent;
  color: var(--md-primary);
  font-size: var(--fs-13);
  cursor: pointer;
  transition: background var(--duration-short) var(--ease-standard);

  &:hover { background: color-mix(in srgb, var(--md-primary) 8%, transparent); }
}
</style>
