<script setup lang="ts">
// 首页的私人漫游卡片（对齐 Android HomeRoamingCard）：胶囊一点就按那个模式开播，点卡片其余位置打开完整的模式面板
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import RoamingModePicker from '@/components/roaming/RoamingModePicker.vue'
import { DEFAULT_ROAMING_MODE, FEATURED_ROAMING_MODES, roamingModeTitleKey } from '@/modules/netease/roamingModes'
import { useRoamingStore } from '@/stores/roaming'

const roaming = useRoamingStore()
const { t } = useI18n()
const showPicker = ref(false)

const subtitle = computed(() => {
  if (!roaming.activeMode) return t('roaming.idle')
  return t(roaming.starting ? 'roaming.starting' : 'roaming.active', { mode: t(roamingModeTitleKey(roaming.activeMode)) })
})

function toggle() {
  if (roaming.activeMode) roaming.stop()
  else roaming.start(DEFAULT_ROAMING_MODE)
}

function stopFromPicker() {
  roaming.stop()
  showPicker.value = false
}
</script>

<template>
  <section class="roaming-card" :aria-label="t('roaming.title')">
    <!-- 整张卡片可点，用铺满的按钮承接，里面的胶囊和开关叠在上面 -->
    <button type="button" class="roaming-card-hit" :aria-label="t('roaming.all_scenes')" @click="showPicker = true" />
    <div class="roaming-card-head">
      <span class="roaming-glyph material-symbols-rounded" aria-hidden="true">{{ roaming.activeMode ? 'graphic_eq' : 'radio' }}</span>
      <div class="roaming-card-text">
        <h2 class="roaming-card-title">{{ t('roaming.title') }}</h2>
        <Transition name="roaming-subtitle" mode="out-in">
          <p :key="subtitle" class="roaming-card-subtitle" role="status">{{ subtitle }}</p>
        </Transition>
      </div>
      <button
        type="button"
        class="roaming-toggle"
        :disabled="roaming.starting"
        :title="t(roaming.activeMode ? 'roaming.stop' : 'roaming.start')"
        :aria-label="t(roaming.activeMode ? 'roaming.stop' : 'roaming.start')"
        @click="toggle"
      >
        <span v-if="roaming.starting" class="material-symbols-rounded spinning">progress_activity</span>
        <span v-else class="material-symbols-rounded filled">{{ roaming.activeMode ? 'stop' : 'play_arrow' }}</span>
      </button>
    </div>
    <div class="roaming-card-chips">
      <div class="roaming-card-featured">
        <button
          v-for="mode in FEATURED_ROAMING_MODES"
          :key="mode.id"
          type="button"
          class="roaming-card-chip"
          :class="{ active: roaming.activeMode?.id === mode.id }"
          :aria-pressed="roaming.activeMode?.id === mode.id"
          @click="roaming.start(mode)"
        >{{ t(roamingModeTitleKey(mode)) }}</button>
      </div>
      <button type="button" class="roaming-card-chip all" @click="showPicker = true">
        {{ t('roaming.all_scenes') }}<span class="material-symbols-rounded" aria-hidden="true">chevron_right</span>
      </button>
    </div>

    <M3Dialog v-model:open="showPicker" :title="t('roaming.title')" icon="radio">
      <p class="roaming-dialog-hint">{{ t('roaming.subtitle') }}</p>
      <RoamingModePicker @picked="showPicker = false" />
      <template #actions="{ close }">
        <button v-if="roaming.activeMode" type="button" class="m3-btn tonal" @click="stopFromPicker">{{ t('roaming.stop') }}</button>
        <button type="button" class="m3-btn filled" @click="close">{{ t('common.close') }}</button>
      </template>
    </M3Dialog>
  </section>
</template>

<style scoped lang="scss">
.roaming-card {
  --roaming-frosted: color-mix(in srgb, var(--md-surface) 58%, transparent);
  position: relative;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  gap: 14px;
  min-width: 0;
  padding: 18px 0;
  overflow: hidden;
  border-radius: var(--radius-lg);
  background: linear-gradient(135deg, var(--md-primary-container), var(--md-tertiary-container));
  color: var(--md-on-primary-container);
  box-shadow: var(--shadow-1), inset 0 0 0 1px var(--hairline);
}

.roaming-card-hit {
  position: absolute;
  inset: 0;
  border-radius: inherit;
  transition: background var(--duration-short);

  &:hover { background: color-mix(in srgb, var(--md-on-primary-container) 5%, transparent); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -3px; }
}

/* 文字区不拦点击，落到底下的整卡按钮上 */
.roaming-card-head {
  position: relative;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 0 18px;
  pointer-events: none;
}

.roaming-glyph {
  display: grid;
  place-items: center;
  flex: 0 0 42px;
  height: 42px;
  border-radius: 50%;
  background: var(--roaming-frosted);
  font-size: 22px;
}

.roaming-card-text { flex: 1; min-width: 0; }

.roaming-card-title {
  font-size: calc(17px * var(--text-scale));
  font-weight: 700;
  letter-spacing: var(--tracking-title);
  line-height: 1.35;
}

.roaming-card-title, .roaming-card-subtitle { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.roaming-card-subtitle { font-size: var(--fs-12); line-height: 1.5; opacity: 0.76; }

.roaming-toggle {
  display: grid;
  place-items: center;
  flex: 0 0 44px;
  height: 44px;
  border-radius: 50%;
  background: var(--md-primary);
  color: var(--md-on-primary);
  pointer-events: auto;
  transition: filter var(--duration-short), transform var(--duration-short);

  &:hover:not(:disabled) { filter: brightness(1.06); transform: scale(1.04); }
  &:active:not(:disabled) { transform: scale(0.96); }
  &:disabled { cursor: default; }
}

/* 用鼠标不方便横向滚动，「全部场景」固定在右侧，常用模式在左边滚动 */
.roaming-card-chips {
  position: relative;
  display: flex;
  gap: 8px;
  padding-right: 18px;
}

.roaming-card-featured {
  display: flex;
  flex: 1;
  gap: 8px;
  min-width: 0;
  padding: 0 14px 0 18px;
  -webkit-mask-image: linear-gradient(90deg, transparent, #000 18px, #000 calc(100% - 18px), transparent);
  mask-image: linear-gradient(90deg, transparent, #000 18px, #000 calc(100% - 18px), transparent);
  overflow-x: auto;
  overscroll-behavior-x: contain;
  scrollbar-width: none;

  &::-webkit-scrollbar { display: none; }
}

.roaming-card-chip {
  display: inline-flex;
  align-items: center;
  flex-shrink: 0;
  height: 34px;
  padding: 0 14px;
  border-radius: var(--radius-full);
  background: var(--roaming-frosted);
  color: inherit;
  font-size: var(--fs-13);
  font-weight: 600;
  white-space: nowrap;
  transition: background var(--duration-short), color var(--duration-short), transform var(--duration-short);

  &:hover { background: color-mix(in srgb, var(--md-surface) 80%, transparent); }
  &:active { transform: scale(0.97); }
  &.active { background: var(--md-primary); color: var(--md-on-primary); }
  &.all { padding-right: 8px; }
  &.all .material-symbols-rounded { font-size: 18px; }
}

.roaming-toggle:focus-visible, .roaming-card-chip:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
.roaming-card-chip:focus-visible { outline-offset: -2px; }

.roaming-dialog-hint { margin-bottom: 14px; font-size: var(--fs-13); }

.roaming-subtitle-enter-active, .roaming-subtitle-leave-active { transition: opacity 140ms ease; }
.roaming-subtitle-enter-from, .roaming-subtitle-leave-to { opacity: 0; }

.spinning { animation: roaming-spin 1s linear infinite; }
@keyframes roaming-spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .spinning { animation-duration: 2.4s; } }
</style>
