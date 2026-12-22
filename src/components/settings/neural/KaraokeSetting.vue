<script setup lang="ts">
// 设置页音频分区里的卡拉 OK：模型和性能模式。开关和响度在播放页的面板里
import { ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useKaraokeStore } from '@/stores/neural/karaoke'
import KaraokeEngineOptions from '@/components/neural/KaraokeEngineOptions.vue'
import SettingReveal from '../content/SettingReveal.vue'

const { t } = useI18n()
const karaoke = useKaraokeStore()
const open = ref(false)
</script>

<template>
  <div class="karaoke-setting">
    <div class="setting-card">
      <div class="setting-icon-wrap"><span class="material-symbols-rounded">mic_external_on</span></div>
      <div class="setting-info">
        <div class="setting-title">{{ t('karaoke.title') }}</div>
        <div class="setting-desc">{{ karaoke.supported ? t('karaoke.desc') : t('neural_model.unavailable') }}</div>
      </div>
      <button v-if="karaoke.supported" type="button" class="m3-chip sm" :aria-expanded="open" @click="open = !open">
        {{ t('karaoke.more') }}
        <span class="material-symbols-rounded karaoke-setting-chevron" :class="{ open }" aria-hidden="true">expand_more</span>
      </button>
    </div>
    <SettingReveal :show="open && karaoke.supported">
      <div class="setting-card karaoke-setting-options"><KaraokeEngineOptions /></div>
    </SettingReveal>
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;

.setting-card.karaoke-setting-options { display: block; }

.karaoke-setting-chevron {
  font-size: 18px;
  transition: transform 0.2s;

  &.open { transform: rotate(180deg); }
}
</style>
