<script setup lang="ts">
// 模组写的一个按钮。它的动作还没做完时转圈，做完才能再点
import { computed } from 'vue'
import ModIconView from '@/components/mods/ModIconView.vue'
import { useDelayedFlag } from '@/composables/useDelayedFlag'
import type { PageButton } from '@/modules/mods/page/model'
import { usePageScene } from './scene'

const props = defineProps<{
  button: PageButton
  /** 有图标时只画图标，名字放在提示里 */
  compact?: boolean
  /** 盖在封面上的圆按钮 */
  floating?: boolean
}>()

const BUSY_AFTER_MS = 300
const { page, isRunning } = usePageScene()
const running = computed(() => isRunning(props.button.action))
const spinning = useDelayedFlag(running, BUSY_AFTER_MS)
const iconOnly = computed(() => (props.compact || props.floating) && !!props.button.icon)
const enabled = computed(() => props.button.enabled && !!props.button.action)

function press() {
  if (enabled.value && !running.value && props.button.action) page.act(props.button.action)
}
</script>

<template>
  <button
    type="button"
    class="page-button"
    :class="[button.style, { icon: iconOnly, floating, quiet: compact && !floating }]"
    :disabled="!enabled"
    :aria-busy="running || undefined"
    :aria-label="iconOnly ? button.title : undefined"
    :title="iconOnly ? button.title : undefined"
    @click.stop="press"
    @dblclick.stop
  >
    <span v-if="spinning" class="ring" aria-hidden="true" />
    <ModIconView v-else-if="button.icon" :icon="button.icon" :size="iconOnly ? 20 : 18" />
    <span v-if="!iconOnly" class="label">{{ button.title }}</span>
  </button>
</template>

<style scoped lang="scss">
.page-button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  min-width: 0;
  max-width: 100%;
  min-height: 36px;
  padding: 0 18px;
  border: 0;
  border-radius: var(--radius-full);
  background: var(--md-secondary-container);
  color: var(--md-on-secondary-container);
  font-family: inherit;
  font-size: var(--fs-13);
  font-weight: 600;
  cursor: pointer;
  transition: filter var(--duration-short), transform var(--duration-short);

  &:hover:not(:disabled) { filter: brightness(1.05); }
  &:active:not(:disabled) { transform: scale(0.97); }
  &:disabled { opacity: 0.45; cursor: default; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
}

.primary { background: var(--md-primary); color: var(--md-on-primary); }
.danger { background: var(--md-error-container); color: var(--md-on-error-container); }

.outline, .text, .quiet { background: transparent; color: inherit; }
.outline { box-shadow: inset 0 0 0 1px var(--md-outline-variant); }
.text { padding: 0 10px; color: var(--md-primary); }
.quiet.danger { color: var(--md-error); }

.outline:hover:not(:disabled), .text:hover:not(:disabled), .quiet:hover:not(:disabled) {
  background: color-mix(in srgb, currentColor 9%, transparent);
  filter: none;
}

.icon { width: 36px; padding: 0; flex-shrink: 0; }

.floating {
  background: var(--md-primary);
  color: var(--md-on-primary);
  box-shadow: 0 4px 14px rgb(0 0 0 / 0.24);
}

.label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

.ring {
  width: 16px;
  height: 16px;
  border: 2px solid currentColor;
  border-top-color: transparent;
  border-radius: 50%;
  animation: page-ring 0.9s linear infinite;
}

@keyframes page-ring { to { transform: rotate(360deg); } }
</style>
