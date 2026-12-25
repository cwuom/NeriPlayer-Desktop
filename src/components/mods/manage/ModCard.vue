<script setup lang="ts">
// 模组管理里的一行：左边图标，中间说明，右边控件。文字可能是模组写的，只当普通文字显示
withDefaults(defineProps<{
  title: string
  icon?: string
  desc?: string
  /** 图标用提醒的颜色 */
  warning?: boolean
  /** 标题用提醒的颜色 */
  danger?: boolean
  /** 整行都能点，点了触发 open */
  clickable?: boolean
  disabled?: boolean
  /** 说明最多显示几行，0 是不限 */
  lines?: number
  /** 控件放在说明下面，占满一行 */
  stacked?: boolean
}>(), { icon: '', desc: '', lines: 0 })
const emit = defineEmits<{ open: [] }>()
</script>

<template>
  <div class="setting-card mod-card" :class="{ clickable: clickable && !disabled, disabled, stacked }">
    <div v-if="icon || $slots.icon" class="setting-icon-wrap" :class="{ warning, plain: $slots.icon }">
      <slot name="icon"><span class="material-symbols-rounded">{{ icon }}</span></slot>
    </div>
    <div class="setting-info">
      <button v-if="clickable" type="button" class="setting-title mod-card-open" :class="{ danger }" :disabled="disabled" @click="emit('open')">{{ title }}</button>
      <div v-else class="setting-title" :class="{ danger }">{{ title }}</div>
      <div v-if="desc" class="setting-desc" :class="{ clamped: lines }" :style="lines ? { '-webkit-line-clamp': lines } : undefined">{{ desc }}</div>
      <slot />
    </div>
    <div v-if="$slots.trailing" class="mod-card-trailing"><slot name="trailing" /></div>
    <span v-else-if="clickable" class="material-symbols-rounded mod-card-chevron" aria-hidden="true">chevron_right</span>
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;

.setting-icon-wrap.warning {
  background: color-mix(in srgb, var(--md-error) 14%, transparent);
  color: var(--md-error);
}

.setting-icon-wrap.plain { width: auto; height: auto; background: none; }
.setting-title.danger { color: var(--md-error); }
.setting-title, .setting-desc { overflow-wrap: anywhere; }

.setting-desc.clamped {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

/* 按钮铺满整行，右边的开关浮在它上面 */
.mod-card-open {
  display: block;
  max-width: 100%;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font-family: inherit;
  line-height: inherit;
  text-align: left;
  cursor: pointer;

  &::after { content: ''; position: absolute; inset: 0; }
  &:disabled { cursor: default; }
  &:focus-visible { outline: none; }
  &:focus-visible::after { outline: 2px solid var(--md-primary); outline-offset: -2px; border-radius: var(--radius-md); }
}

.mod-card.disabled { opacity: 0.5; }

.mod-card-trailing {
  position: relative;
  z-index: 1;
  display: flex;
  align-items: center;
  flex-shrink: 0;
  gap: 8px;
}

.mod-card.stacked {
  flex-wrap: wrap;

  .mod-card-trailing { flex: 1 0 100%; }
  .setting-icon-wrap ~ .mod-card-trailing { flex-basis: calc(100% - 50px); margin-left: 50px; }
}

.mod-card-chevron {
  flex-shrink: 0;
  font-size: 20px;
  color: var(--md-on-surface-variant);
  opacity: 0.6;
}
</style>
