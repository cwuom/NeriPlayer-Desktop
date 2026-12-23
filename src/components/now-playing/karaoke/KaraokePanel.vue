<script setup lang="ts">
// 卡拉 OK 面板（对齐 Android KaraokeSheet）：工具栏弹层与「更多」菜单的子视图共用
import { computed, onUnmounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useSettingsStore } from '@/stores/settings'
import { useKaraokeStore } from '@/stores/neural/karaoke'
import {
  KARAOKE_LEVEL_MAX, KARAOKE_LEVEL_STEP, KARAOKE_PRESETS, karaokeStatusKey, type KaraokeLevels,
} from '@/modules/neural/karaoke'
import { vocalPackage } from '@/modules/neural/models'
import ExpandReveal from '@/components/neural/ExpandReveal.vue'
import ModelInstall from '@/components/neural/ModelInstall.vue'
import KaraokeEngineOptions from '@/components/neural/KaraokeEngineOptions.vue'
import EditableRangeValue from '@/components/ui/EditableRangeValue.vue'

const { t } = useI18n()
const settings = useSettingsStore()
const karaoke = useKaraokeStore()
const showEngine = ref(false)
onUnmounted(karaoke.watchStatus())

const percent = (value: number) => `${Math.round(value * 100)}%`
const statusText = computed(() => karaoke.supported
  ? t(karaokeStatusKey(karaoke.enabled, settings.karaoke, karaoke.status), {
      vocals: percent(settings.karaoke.vocalLevel),
      accompaniment: percent(settings.karaoke.accompanimentLevel),
    })
  // 面板开着时才发现运行库载入不了
  : t('neural_model.unavailable'))
const levels: { key: keyof KaraokeLevels, icon: string, label: string }[] = [
  { key: 'vocalLevel', icon: 'record_voice_over', label: 'karaoke.vocals' },
  { key: 'accompanimentLevel', icon: 'music_note', label: 'karaoke.accompaniment' },
]
const fill = (value: number) => ({ '--slider-fill': `${value / KARAOKE_LEVEL_MAX * 100}%` })
</script>

<template>
  <div class="karaoke-panel">
    <div class="karaoke-hero">
      <span class="material-symbols-rounded karaoke-badge" :class="{ active: karaoke.enabled }" aria-hidden="true">mic_external_on</span>
      <div class="karaoke-hero-info">
        <span class="karaoke-title">{{ t('karaoke.title') }}</span>
        <span class="karaoke-status" aria-live="polite">{{ statusText }}</span>
      </div>
      <label class="m3-switch karaoke-switch">
        <input type="checkbox" :checked="karaoke.enabled" :disabled="!(karaoke.ready && karaoke.supported) && !karaoke.enabled" :aria-label="t('karaoke.title')"
          @change="karaoke.setEnabled(($event.target as HTMLInputElement).checked)" />
        <span class="track"><span class="thumb"></span></span>
      </label>
    </div>

    <Transition name="np-more-swap" mode="out-in">
      <div v-if="karaoke.ready" class="karaoke-mixer" :class="{ disabled: !karaoke.enabled }">
        <div class="karaoke-levels">
          <template v-for="{ key, icon, label } in levels" :key="key">
            <span class="material-symbols-rounded" aria-hidden="true">{{ icon }}</span>
            <span class="karaoke-level-label">{{ t(label) }}</span>
            <input type="range" min="0" :max="KARAOKE_LEVEL_MAX" :step="KARAOKE_LEVEL_STEP" :value="settings.karaoke[key]"
              class="m3-slider karaoke-slider" :style="fill(settings.karaoke[key])" :disabled="!karaoke.enabled"
              :aria-label="t(label)" :aria-valuetext="percent(settings.karaoke[key])"
              @input="karaoke.update({ [key]: parseFloat(($event.target as HTMLInputElement).value) })" />
            <EditableRangeValue class="karaoke-value" :model-value="settings.karaoke[key]" :min="0" :max="KARAOKE_LEVEL_MAX"
              :step="KARAOKE_LEVEL_STEP" :input-scale="100" :display-value="percent(settings.karaoke[key])" input-suffix="%"
              :disabled="!karaoke.enabled" :aria-label="t(label)" @update:model-value="karaoke.update({ [key]: $event })" />
          </template>
        </div>
        <div class="karaoke-presets" role="radiogroup" :aria-label="t('karaoke.presets')">
          <button v-for="{ id } in KARAOKE_PRESETS" :key="id" type="button" role="radio" class="karaoke-preset"
            :class="{ active: karaoke.preset === id }" :aria-checked="karaoke.preset === id" :disabled="!karaoke.enabled"
            @click="karaoke.applyPreset(id)">{{ t(`karaoke.preset_${id}`) }}</button>
        </div>
      </div>
      <div v-else class="karaoke-card">
        <span class="karaoke-card-title">{{ t('karaoke.setup_title') }}</span>
        <ModelInstall :model-package="vocalPackage(settings.karaoke.tier)" :description="t('karaoke.setup_desc')" :after-install="() => karaoke.setEnabled(true)" />
      </div>
    </Transition>

    <div>
      <button type="button" class="karaoke-more" :aria-expanded="showEngine" @click="showEngine = !showEngine">
        {{ t('karaoke.more') }}
        <span class="material-symbols-rounded" :class="{ open: showEngine }" aria-hidden="true">expand_more</span>
      </button>
      <ExpandReveal :show="showEngine"><KaraokeEngineOptions class="karaoke-engine-options" /></ExpandReveal>
    </div>
  </div>
</template>

<style scoped lang="scss">
/* 只出现在播放页的深色玻璃上，颜色固定为白色透明度阶梯，不随应用明暗主题变化 */
.karaoke-panel {
  --neural-fg: rgba(255, 255, 255, 0.92);
  --neural-dim: rgba(255, 255, 255, 0.6);
  --neural-fill: rgba(255, 255, 255, 0.1);
  --neural-card: rgba(255, 255, 255, 0.055);
  --neural-thumb: rgba(255, 255, 255, 0.2);
  --neural-accent: var(--np-primary, var(--np-accent, #fff));
  --neural-on-accent: var(--np-on-primary, #111);
  --neural-error: #ff9e94;
  display: flex;
  flex-direction: column;
  gap: 16px;
  color: var(--neural-fg);
}

.karaoke-hero { display: flex; align-items: center; gap: 12px; }

.karaoke-badge {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 40px;
  height: 40px;
  border-radius: 50%;
  background: var(--neural-fill);
  color: var(--neural-dim);
  font-size: 22px;
  transition: background 0.2s, color 0.2s;

  &.active { background: var(--neural-accent); color: var(--neural-on-accent); }
}

.karaoke-hero-info { display: flex; flex: 1; flex-direction: column; gap: 2px; min-width: 0; }
.karaoke-title { font-size: var(--fs-15, 15px); font-weight: 600; }
.karaoke-status { color: var(--neural-dim); font-size: var(--fs-12); line-height: 1.45; font-variant-numeric: tabular-nums; }

/* 全局 .m3-switch 的关态轨道取自应用主题表面色，浅色主题下会在深色玻璃上发白 */
.karaoke-switch {
  .track { background: rgba(255, 255, 255, 0.18); }
  &:hover input:not(:disabled) + .track { background: rgba(255, 255, 255, 0.26); }
  input:checked + .track { background: var(--neural-accent); }
  input:focus-visible + .track { outline-color: rgba(255, 255, 255, 0.85); }
}

.karaoke-mixer {
  display: flex;
  flex-direction: column;
  gap: 12px;
  transition: opacity 0.2s;

  &.disabled { opacity: 0.45; }
}

/* 两行共用列宽，标签长短不一时滑块仍然对齐 */
.karaoke-levels {
  display: grid;
  grid-template-columns: auto auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 12px 10px;

  > .material-symbols-rounded { color: var(--neural-dim); font-size: 20px; }
}

.karaoke-level-label {
  max-width: 84px;
  overflow: hidden;
  font-size: var(--fs-13);
  font-weight: 500;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.karaoke-slider {
  width: 100%;
  min-width: 0;
  --slider-track: rgba(255, 255, 255, 0.16);

  &::-webkit-slider-runnable-track {
    background: linear-gradient(to right, var(--neural-accent) var(--slider-fill, 0%), var(--slider-track) var(--slider-fill, 0%));
  }
  &::-moz-range-progress { background: var(--neural-accent); }
  &:focus-visible::-webkit-slider-thumb { box-shadow: 0 0 0 3px rgba(255, 255, 255, 0.4), 0 2px 6px rgb(0 0 0 / 0.3); }
}

.karaoke-value {
  min-width: 48px;
  padding: 3px 8px;
  border-radius: var(--radius-full);
  background: rgba(255, 255, 255, 0.08);
  font-size: var(--fs-12);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  text-align: center;
}

.karaoke-presets {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 6px;
}

.karaoke-preset {
  min-width: 0;
  min-height: 34px;
  padding: 0 6px;
  border: none;
  border-radius: 12px;
  background: var(--neural-fill);
  color: rgba(255, 255, 255, 0.75);
  font-size: var(--fs-12);
  font-weight: 500;
  line-height: 1.2;
  cursor: pointer;
  transition: background 0.15s, color 0.15s;

  &:hover:not(:disabled, .active) { background: rgba(255, 255, 255, 0.16); }
  &.active { background: var(--neural-accent); color: var(--neural-on-accent); font-weight: 600; }
  &:disabled { cursor: default; }
  &:focus-visible { outline: 2px solid rgba(255, 255, 255, 0.85); outline-offset: 2px; }
}

.karaoke-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 14px;
  border-radius: 14px;
  background: var(--neural-card);
}

.karaoke-engine-options { padding-top: 16px; }

.karaoke-card-title { font-size: var(--fs-13); font-weight: 600; }

.karaoke-more {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 0;
  border: none;
  background: transparent;
  color: var(--neural-dim);
  font-size: var(--fs-12);
  font-weight: 600;
  cursor: pointer;

  .material-symbols-rounded { font-size: 18px; transition: transform 0.2s; }
  .open { transform: rotate(180deg); }
  &:hover { color: var(--neural-fg); }
  &:focus-visible { outline: 2px solid rgba(255, 255, 255, 0.85); outline-offset: 4px; border-radius: 6px; }
}

@media (prefers-reduced-motion: reduce) {
  .karaoke-more .material-symbols-rounded { transition: none; }
}
</style>
