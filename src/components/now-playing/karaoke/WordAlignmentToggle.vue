<script setup lang="ts">
// 「更多」菜单歌词分组里的一行：开关，以及这首歌对到哪一步（对齐 Android LyricWordAlignmentToggle）
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { useWordAlignmentStore } from '@/stores/neural/wordAlignment'
import { wordAlignmentText } from '@/modules/neural/wordAlignment'
import ExpandReveal from '@/components/neural/ExpandReveal.vue'
import ModelInstall from '@/components/neural/ModelInstall.vue'
import NeuralProgress from '@/components/neural/NeuralProgress.vue'
import { useWordAlignmentToggle } from '@/components/neural/useWordAlignmentToggle'

const { t } = useI18n()
const alignment = useWordAlignmentStore()
const { settings, installed, supported, description, installing, setEnabled } = useWordAlignmentToggle()

const status = computed(() => {
  if (!settings.lyricWordAlignmentEnabled) return description.value
  const { key, params } = wordAlignmentText(alignment.state, alignment.hasLyrics)
  return t(key, params ?? {})
})
const showsSong = computed(() => settings.lyricWordAlignmentEnabled && !installing.value)
/** 自带逐字时间的歌词，换到哪一步都能换回去 */
const action = computed(() => {
  if (!showsSong.value || !alignment.hasLyrics) return null
  const { state } = alignment
  if (state.kind === 'nativeTimes') return { label: t('word_alignment.recalibrate'), run: alignment.recalibrate }
  if (state.kind === 'aligned' && state.recalibrated) return { label: t('word_alignment.restore'), run: alignment.restore }
  return null
})
</script>

<template>
  <template v-if="supported">
    <label class="np-more-list-item" :title="description">
      <span class="material-symbols-rounded">hearing</span>
      <span class="np-more-list-info"><span class="np-more-list-headline">{{ t('word_alignment.title') }}</span></span>
      <span class="m3-switch word-alignment-switch">
        <input type="checkbox" :checked="settings.lyricWordAlignmentEnabled" :aria-label="t('word_alignment.title')"
          @change="setEnabled(($event.target as HTMLInputElement).checked)" />
        <span class="track"><span class="thumb"></span></span>
      </span>
    </label>
    <ExpandReveal :show="installing || showsSong || !installed">
      <div class="word-alignment-detail">
        <ModelInstall v-if="installing" model-package="lyricAlignment" :description="description" hide-installed />
        <template v-else>
          <p class="word-alignment-status" aria-live="polite">{{ status }}</p>
          <NeuralProgress v-if="showsSong && alignment.state.kind === 'listening'" :value="alignment.state.progress" />
          <button v-if="action" type="button" class="neural-action" @click="action.run()">{{ action.label }}</button>
        </template>
      </div>
    </ExpandReveal>
  </template>
</template>

<style scoped lang="scss">
@use '@/components/neural/neural';

/* 与图标列右侧的文字对齐：10px 内边距 + 20px 图标 + 11px 间距 */
.word-alignment-detail {
  --neural-fg: rgba(255, 255, 255, 0.92);
  --neural-dim: rgba(255, 255, 255, 0.6);
  --neural-fill: rgba(255, 255, 255, 0.1);
  --neural-accent: var(--np-accent, #fff);
  --neural-on-accent: #111;
  --neural-error: #ff9e94;
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 7px;
  padding: 0 10px 8px 41px;

  > .neural-progress { align-self: stretch; }
}

.word-alignment-status {
  margin: 0;
  color: var(--neural-dim);
  font-size: var(--fs-12);
  line-height: 1.45;
  font-variant-numeric: tabular-nums;
}

.word-alignment-switch {
  .track { background: rgba(255, 255, 255, 0.18); }
  &:hover input:not(:disabled) + .track { background: rgba(255, 255, 255, 0.26); }
  input:checked + .track { background: var(--np-accent, #fff); }
  input:focus-visible + .track { outline-color: rgba(255, 255, 255, 0.85); }
}
</style>
