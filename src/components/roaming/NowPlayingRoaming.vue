<script setup lang="ts">
// 更多面板的私人漫游子视图：选中即开播，正在漫游时可以在这里结束
import { useI18n } from 'vue-i18n'
import RoamingModePicker from '@/components/roaming/RoamingModePicker.vue'
import { useRoamingStore } from '@/stores/roaming'
import { useNowPlayingSheetContext } from '@/components/now-playing/sheetContext'

const { goBackToMain, hideMoreSheet } = useNowPlayingSheetContext()
const roaming = useRoamingStore()
const { t } = useI18n()

function stop() {
  roaming.stop()
  hideMoreSheet()
}
</script>

<template>
  <div class="np-more-sub-header">
    <button class="np-more-back" :aria-label="t('common.back')" @click="goBackToMain()">
      <span class="material-symbols-rounded">arrow_back</span>
    </button>
    <h4 class="np-more-title">{{ t('roaming.title') }}</h4>
    <button v-if="roaming.activeMode" class="np-more-header-action" @click="stop">
      <span class="material-symbols-rounded">stop</span>
      {{ t('roaming.stop') }}
    </button>
  </div>
  <div class="np-more-item">
    <p class="np-more-hint">{{ t('roaming.subtitle') }}</p>
    <RoamingModePicker on-dark @picked="hideMoreSheet()" />
  </div>
</template>
