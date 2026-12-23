<script setup lang="ts">
// 设置页歌词分区里的「自动对齐逐字歌词」
import { useI18n } from 'vue-i18n'
import { useWordAlignmentToggle } from '@/components/neural/useWordAlignmentToggle'
import ExpandReveal from '@/components/neural/ExpandReveal.vue'
import ModelInstall from '@/components/neural/ModelInstall.vue'

const { t } = useI18n()
const { settings, installed, hasLeftovers, supported, description, installing, setEnabled } = useWordAlignmentToggle()
</script>

<template>
  <div class="setting-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">hearing</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ t('word_alignment.title') }}</div>
      <div class="setting-desc">{{ supported ? description : t('neural_model.unavailable') }}</div>
      <!-- 关着的时候也能删掉模型和没下完的部分 -->
      <ExpandReveal :show="installed || hasLeftovers || (supported && installing)">
        <ModelInstall class="word-alignment-model" model-package="lyricAlignment"
          :after-remove="() => { settings.lyricWordAlignmentEnabled = false }" />
      </ExpandReveal>
    </div>
    <label class="m3-switch">
      <input type="checkbox" :checked="supported && settings.lyricWordAlignmentEnabled" :disabled="!supported" :aria-label="t('word_alignment.title')"
        @change="setEnabled(($event.target as HTMLInputElement).checked)" />
      <span class="track"><span class="thumb"><span v-if="supported && settings.lyricWordAlignmentEnabled" class="material-symbols-rounded" style="font-size: 14px">check</span></span></span>
    </label>
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;

.word-alignment-model { padding-top: 8px; }
</style>
