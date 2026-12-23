<script setup lang="ts">
// 卡拉 OK 的性能模式和模型，播放页面板与设置页共用
import { computed, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { useSettingsStore } from '@/stores/settings'
import { useKaraokeStore } from '@/stores/neural/karaoke'
import { useNeuralModelsStore } from '@/stores/neural/models'
import { KARAOKE_MODES, VOCAL_TIERS } from '@/modules/neural/karaoke'
import { vocalPackage } from '@/modules/neural/models'
import ExpandReveal from './ExpandReveal.vue'
import ModelInstall from './ModelInstall.vue'

const { t } = useI18n()
const settings = useSettingsStore()
const karaoke = useKaraokeStore()
const models = useNeuralModelsStore()
onUnmounted(karaoke.watchStatus())

const stats = computed(() => {
  const status = karaoke.status
  if (!karaoke.separating || status?.speed == null) return ''
  return [
    t('karaoke.stat_speed', { value: status.speed >= 10 ? Math.round(status.speed) : status.speed.toFixed(1) }),
    t('karaoke.stat_buffer', { value: status.bufferedSeconds.toFixed(1) }),
    status.threads == null ? '' : t('karaoke.stat_threads', { value: status.threads }),
    status.memoryMb == null ? '' : t('karaoke.stat_memory', { value: status.memoryMb }),
  ].filter(Boolean).join(' · ')
})

const tiers = computed(() => VOCAL_TIERS.map(tier => ({
  tier,
  modelPackage: vocalPackage(tier),
  memoryMb: models.modelOf(vocalPackage(tier))?.memoryMb ?? 0,
})))
</script>

<template>
  <div class="karaoke-engine">
    <div class="engine-heading">{{ t('karaoke.performance') }}</div>
    <div class="engine-modes" role="radiogroup" :aria-label="t('karaoke.performance')">
      <button
        v-for="mode in KARAOKE_MODES"
        :key="mode"
        type="button"
        class="engine-mode"
        :class="{ active: settings.karaoke.mode === mode }"
        role="radio"
        :aria-checked="settings.karaoke.mode === mode"
        @click="karaoke.update({ mode })"
      >{{ t(`karaoke.mode_${mode}`) }}</button>
    </div>
    <p class="engine-desc">{{ t(`karaoke.mode_${settings.karaoke.mode}_desc`) }}</p>
    <ExpandReveal :show="stats !== ''">
      <p class="engine-desc engine-stats">{{ stats }}</p>
      <p v-if="karaoke.status?.lighter" class="engine-desc">{{ t('karaoke.lighter') }}</p>
    </ExpandReveal>

    <div class="engine-heading">{{ t('karaoke.models') }}</div>
    <div role="radiogroup" :aria-label="t('karaoke.models')" class="engine-tiers">
      <div v-for="{ tier, modelPackage, memoryMb } in tiers" :key="tier" class="engine-tier" :class="{ active: settings.karaoke.tier === tier }">
        <button type="button" class="engine-tier-main" role="radio" :aria-checked="settings.karaoke.tier === tier" @click="karaoke.update({ tier })">
          <span class="material-symbols-rounded" aria-hidden="true">{{ settings.karaoke.tier === tier ? 'radio_button_checked' : 'radio_button_unchecked' }}</span>
          <span class="engine-tier-info">
            <span class="engine-tier-title">{{ t(`karaoke.model_${tier}`) }}</span>
            <span class="engine-desc">{{ t(`karaoke.model_${tier}_desc`) }}{{ t('karaoke.model_memory', { value: memoryMb }) }}</span>
          </span>
        </button>
        <ModelInstall class="engine-tier-install" :model-package="modelPackage" />
      </div>
    </div>
  </div>
</template>

<style scoped lang="scss">
.karaoke-engine { display: flex; flex-direction: column; gap: 8px; }

.engine-heading {
  color: var(--neural-fg, var(--md-on-surface));
  font-size: var(--fs-13);
  font-weight: 600;

  &:not(:first-child) { margin-top: 8px; }
}

.engine-modes {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 2px;
  padding: 3px;
  border-radius: var(--radius-full);
  background: var(--neural-fill, var(--md-surface-container-high));
}

.engine-mode {
  min-width: 0;
  height: 30px;
  padding: 0 4px;
  overflow: hidden;
  border: none;
  border-radius: var(--radius-full);
  background: transparent;
  color: var(--neural-dim, var(--md-on-surface-variant));
  font-size: var(--fs-12);
  font-weight: 500;
  text-overflow: ellipsis;
  white-space: nowrap;
  cursor: pointer;
  transition: background 0.15s, color 0.15s;

  &.active {
    background: var(--neural-thumb, var(--md-surface-container-lowest));
    color: var(--neural-fg, var(--md-on-surface));
    font-weight: 600;
  }
  &:focus-visible { outline: 2px solid var(--neural-accent, var(--md-primary)); outline-offset: -2px; }
}

.engine-desc {
  margin: 0;
  color: var(--neural-dim, var(--md-on-surface-variant));
  font-size: var(--fs-12);
  line-height: 1.5;
}

.engine-stats { font-variant-numeric: tabular-nums; }

.engine-tiers { display: flex; flex-direction: column; gap: 8px; }

.engine-tier {
  padding: 10px 12px 12px;
  border-radius: 14px;
  background: var(--neural-card, var(--md-surface-container-low));
  box-shadow: inset 0 0 0 1px transparent;
  transition: box-shadow 0.15s;

  &.active { box-shadow: inset 0 0 0 1.5px var(--neural-accent, var(--md-primary)); }
}

.engine-tier-main {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  width: 100%;
  padding: 0;
  border: none;
  background: transparent;
  color: var(--neural-fg, var(--md-on-surface));
  text-align: left;
  cursor: pointer;

  .material-symbols-rounded { font-size: 20px; }
  &:focus-visible { outline: 2px solid var(--neural-accent, var(--md-primary)); outline-offset: 4px; border-radius: 8px; }
}

.engine-tier-info { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
.engine-tier-title { font-size: var(--fs-13); font-weight: 600; }
.engine-tier-install { margin: 8px 0 0 30px; }
</style>
