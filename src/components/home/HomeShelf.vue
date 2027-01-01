<script setup lang="ts">
import { onUpdated, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useScrollRow } from '@/composables/useScrollRow'
import { ensureRovingTabStop, moveRovingFocus, syncRovingTabStop } from '@/modules/layout/rovingFocus'

// 首页横向货架：标题行 + 可横向滚动的卡片行。宽窄屏都保持同一套卡片尺寸，不会因列数变化丢内容；
// 翻页按钮只在装不下时出现，键盘用左右方向键在卡片之间移动
defineProps<{
  title: string
  /** 「查看全部」按钮文案；为空时不显示 */
  moreLabel?: string
  /** 还没有内容、正在加载时显示占位卡片 */
  loading?: boolean
  errorText?: string
}>()

const emit = defineEmits<{ more: []; retry: [] }>()
const PLACEHOLDERS = 8
const { t } = useI18n()
const rowRef = ref<HTMLElement | null>(null)
const { canPrev, canNext, updateEdges, page } = useScrollRow(rowRef)
// 卡片从插槽进来，换了一批时只有这里知道
onUpdated(() => ensureRovingTabStop(rowRef.value))
</script>

<template>
  <section class="home-shelf" :aria-label="title">
    <header class="shelf-header">
      <h2 class="shelf-title">{{ title }}</h2>
      <button v-if="moreLabel" type="button" class="shelf-more" @click="emit('more')">
        {{ moreLabel }}<span class="material-symbols-rounded" aria-hidden="true">chevron_right</span>
      </button>
      <Transition name="shelf-nav">
        <div v-if="canPrev || canNext" class="shelf-nav">
          <button type="button" :disabled="!canPrev" :aria-label="t('home.previous_page')" @click="page(-1)">
            <span class="material-symbols-rounded">chevron_left</span>
          </button>
          <button type="button" :disabled="!canNext" :aria-label="t('home.next_page')" @click="page(1)">
            <span class="material-symbols-rounded">chevron_right</span>
          </button>
        </div>
      </Transition>
    </header>
    <div v-if="errorText" class="shelf-error" role="status">
      <span>{{ errorText }}</span>
      <button type="button" class="home-action" @click="emit('retry')">{{ t('player.retry') }}</button>
    </div>
    <div v-show="loading" class="shelf-row shelf-loading" role="status" :aria-label="t('player.loading')">
      <span v-for="index in PLACEHOLDERS" :key="index" :style="{ '--card': index }" />
    </div>
    <div
      v-show="!loading"
      ref="rowRef"
      class="shelf-row"
      :class="{ 'fade-start': canPrev, 'fade-end': canNext }"
      @scroll.passive="updateEdges"
      @focusin="syncRovingTabStop"
      @keydown="moveRovingFocus($event, { axis: 'horizontal' })"
    >
      <slot />
    </div>
  </section>
</template>

<style scoped lang="scss">
@use './homeSection.scss' as section;
@use '@/styles/restingRow' as row;

.shelf-header { @include section.header; }
.shelf-title { @include section.title; }
.shelf-more { @include section.more; }
.shelf-nav { @include section.pager; }

.shelf-nav-enter-active, .shelf-nav-leave-active { transition: opacity 160ms var(--ease-standard); }
.shelf-nav-enter-from, .shelf-nav-leave-to { opacity: 0; }

.shelf-error { @include section.failure; }
.home-action { @include section.action; }

.shelf-loading {
  overflow: hidden;
  span {
    aspect-ratio: 1;
    margin-bottom: 40px;
    border-radius: 16px;
    background: color-mix(in srgb, var(--md-on-surface) 7%, transparent);
    opacity: calc(1.05 - var(--card) * 0.12);
  }
}

.shelf-row {
  display: grid;
  grid-auto-flow: column;
  grid-auto-columns: clamp(140px, 14cqi, 184px);
  gap: 20px;
  @include row.resting-row;
  overscroll-behavior-x: contain;
  scroll-snap-type: x proximity;
  scroll-padding-inline: 24px;
  /* 封面悬停时会上浮并投下阴影，四周留出位置，不被滚动容器裁掉 */
  padding: 10px 24px 34px;
  margin: -10px -24px -34px;
  scrollbar-width: none;

  @include section.edge-fade;

  &::-webkit-scrollbar { display: none; }
  > :deep(*) { scroll-snap-align: start; }
}
</style>
