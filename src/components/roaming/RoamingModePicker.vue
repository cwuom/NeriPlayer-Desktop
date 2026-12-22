<script setup lang="ts">
// 私人漫游的模式选择，首页弹窗和播放页「更多」共用（对齐 Android NeteaseRoamingSheet）：
// 上面三张卡是推荐策略，下面按场景 / 情绪 / 曲风 / 语种分组，点任何一项立刻开播
import { useI18n } from 'vue-i18n'
import {
  ROAMING_SCENE_GROUPS, roamingModeTitleKey, roamingModesOf, type RoamingMode,
} from '@/modules/netease/roamingModes'
import { useRoamingStore } from '@/stores/roaming'

defineProps<{ onDark?: boolean }>()
const emit = defineEmits<{ picked: [] }>()
const roaming = useRoamingStore()
const { t } = useI18n()

const STRATEGY_ICONS: Record<string, string> = { DEFAULT: 'auto_awesome', FAMILIAR: 'favorite', EXPLORE: 'explore' }
const strategies = roamingModesOf('mode')
const sceneGroups = ROAMING_SCENE_GROUPS.map(group => ({ group, modes: roamingModesOf(group) }))

const isActive = (mode: RoamingMode) => roaming.activeMode?.id === mode.id

function pick(mode: RoamingMode) {
  roaming.start(mode)
  emit('picked')
}
</script>

<template>
  <div class="roaming-picker" :class="{ 'on-dark': onDark }">
    <div class="roaming-strategies" role="group" :aria-label="t('roaming.groups.mode')">
      <button
        v-for="mode in strategies"
        :key="mode.id"
        type="button"
        class="roaming-strategy"
        :class="{ active: isActive(mode) }"
        :aria-pressed="isActive(mode)"
        @click="pick(mode)"
      >
        <span class="material-symbols-rounded" aria-hidden="true">{{ STRATEGY_ICONS[mode.id] }}</span>
        <span class="roaming-strategy-name">{{ t(roamingModeTitleKey(mode)) }}</span>
        <span class="roaming-strategy-desc">{{ t(`roaming.descriptions.${mode.id}`) }}</span>
      </button>
    </div>
    <section v-for="{ group, modes } in sceneGroups" :key="group" class="roaming-group">
      <h5 class="roaming-group-title">{{ t(`roaming.groups.${group}`) }}</h5>
      <div class="roaming-chips">
        <button
          v-for="mode in modes"
          :key="mode.id"
          type="button"
          class="roaming-chip"
          :class="{ active: isActive(mode) }"
          :aria-pressed="isActive(mode)"
          @click="pick(mode)"
        >{{ t(roamingModeTitleKey(mode)) }}</button>
      </div>
    </section>
  </div>
</template>

<style scoped lang="scss">
.roaming-picker {
  /* 深色主题的弹窗底色就是 surface-container-high，用半透明叠色才看得出边界 */
  --roaming-item: color-mix(in srgb, var(--md-on-surface) 7%, transparent);
  --roaming-item-hover: color-mix(in srgb, var(--md-on-surface) 12%, transparent);
  --roaming-text: var(--md-on-surface);
  --roaming-muted: var(--md-on-surface-variant);
  --roaming-active-card: var(--md-primary-container);
  --roaming-active-text: var(--md-on-primary-container);
  --roaming-active-icon: var(--md-primary);
  /* 弹窗正文是 pre-line，模板里的换行会撑出空行 */
  white-space: normal;
  user-select: none;

  /* 播放页的面板恒为深色玻璃，不跟随主题 */
  &.on-dark {
    --roaming-item: rgb(255 255 255 / 0.08);
    --roaming-item-hover: rgb(255 255 255 / 0.14);
    --roaming-text: rgb(255 255 255 / 0.88);
    --roaming-muted: rgb(255 255 255 / 0.56);
    --roaming-active-card: var(--md-primary);
    --roaming-active-text: var(--md-on-primary);
    --roaming-active-icon: var(--md-on-primary);
  }
}

.roaming-strategies {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 10px;
}

.roaming-strategy {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  min-width: 0;
  padding: 14px 12px;
  border-radius: var(--radius-md);
  background: var(--roaming-item);
  color: var(--roaming-text);
  text-align: left;
  transition: background var(--duration-short), color var(--duration-short), transform var(--duration-short);

  > .material-symbols-rounded {
    margin-bottom: 8px;
    font-size: 22px;
    color: var(--roaming-muted);
    transition: color var(--duration-short);
  }

  &:hover { background: var(--roaming-item-hover); }
  &:active { transform: scale(0.98); }

  &.active {
    background: var(--roaming-active-card);
    color: var(--roaming-active-text);

    > .material-symbols-rounded { color: var(--roaming-active-icon); }
  }
}

.roaming-strategy-name {
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--fs-14);
  font-weight: 650;
  line-height: 1.4;
}

.roaming-strategy-desc {
  margin-top: 2px;
  font-size: var(--fs-12);
  line-height: 1.4;
  opacity: 0.72;
}

.roaming-group-title {
  margin: 20px 0 10px;
  font-size: var(--fs-13);
  font-weight: 600;
  line-height: 1.4;
  color: var(--roaming-muted);
}

.roaming-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.roaming-chip {
  min-height: 34px;
  padding: 0 14px;
  border-radius: var(--radius-full);
  background: var(--roaming-item);
  color: var(--roaming-text);
  font-size: var(--fs-13);
  font-weight: 550;
  transition: background var(--duration-short), color var(--duration-short), transform var(--duration-short);

  &:hover { background: var(--roaming-item-hover); }
  &:active { transform: scale(0.97); }
  &.active { background: var(--md-primary); color: var(--md-on-primary); }
}

button:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
</style>
