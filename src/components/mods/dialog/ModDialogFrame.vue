<script setup lang="ts">
// 模组弹窗共用的外框。标题下面写着是哪个模组弹的，这一行模组改不掉
import { ref } from 'vue'
import { useDialogFocus } from '@/composables/useDialogFocus'
import { useEscapeClose } from '@/composables/useEscapeClose'
import { isImeKey } from '@/modules/shortcuts/imeKey'

const props = withDefaults(defineProps<{
  title: string
  /** 弹窗是谁的 */
  from?: string
  /** 内容多的宽一些 */
  wide?: boolean
  /** 点外面不关，例如正在做的事 */
  modal?: boolean
}>(), { from: '' })
const emit = defineEmits<{ close: [], confirm: [] }>()

const overlay = ref<HTMLDivElement>()
const panel = ref<HTMLDivElement>()

function pressOutside(event: MouseEvent) {
  if (event.target === overlay.value && !props.modal) emit('close')
}

// 刚打开时焦点在窗口本身，这时的回车和按住不放的连发都不算确认
function onEnter(event: KeyboardEvent) {
  const target = event.target as HTMLElement
  if (event.defaultPrevented || isImeKey(event) || event.repeat || target === panel.value) return
  if (target.closest('textarea, button, [role="button"]')) return
  event.preventDefault()
  emit('confirm')
}

useEscapeClose(() => true, () => emit('close'))
const { keepTabInside } = useDialogFocus(() => true, panel)
</script>

<template>
  <div ref="overlay" class="mod-dialog-overlay" @click="pressOutside">
    <div
      ref="panel"
      class="mod-dialog"
      :class="{ wide }"
      role="dialog"
      aria-modal="true"
      :aria-label="title"
      tabindex="-1"
      @keydown.enter="onEnter"
      @keydown.tab="keepTabInside"
    >
      <header class="head">
        <slot name="icon" />
        <div class="names">
          <div class="title">{{ title }}</div>
          <div v-if="from" class="from">{{ from }}</div>
        </div>
      </header>
      <div v-if="$slots.default" class="body"><slot /></div>
      <footer class="actions"><slot name="actions" /></footer>
    </div>
  </div>
</template>

<style scoped lang="scss">
.mod-dialog-overlay {
  position: fixed;
  inset: 0;
  z-index: 9000;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  background: rgb(0 0 0 / 0.32);
  -webkit-backdrop-filter: blur(6px) saturate(1.1);
  backdrop-filter: blur(6px) saturate(1.1);
}

.mod-dialog {
  --page-inset: 22px;
  --page-card: color-mix(in srgb, var(--md-on-surface) 5%, transparent);
  --page-sticky-ground: var(--clean-dialog-surface);
  /* 深色下弹窗自己就是 container-high，按钮和搜索框要再亮一点才看得见 */
  --ask-control: color-mix(in srgb, var(--md-on-surface) 7%, var(--clean-dialog-surface));
  display: flex;
  flex-direction: column;
  width: 420px;
  max-width: 100%;
  max-height: calc(100vh - 48px);
  border-radius: var(--radius-xl);
  background: var(--clean-dialog-surface);
  box-shadow: var(--shadow-3), 0 0 0 1px var(--hairline);
  color: var(--md-on-surface);
  outline: none;
}

.wide { width: 560px; }

.head { display: flex; align-items: center; flex-shrink: 0; gap: 12px; padding: 22px 22px 12px; }
.names { flex: 1; min-width: 0; }

.title {
  font-size: calc(18px * var(--text-scale));
  font-weight: 700;
  letter-spacing: var(--tracking-title);
  line-height: 1.3;
  overflow-wrap: anywhere;
}

.from { margin-top: 2px; color: var(--md-on-surface-variant); font-size: var(--fs-12); overflow-wrap: anywhere; }

.body {
  min-height: 0;
  padding: 0 22px 4px;
  overflow: auto;
  overscroll-behavior: contain;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-14);
  line-height: 1.6;
}

.actions { --md-surface-container-high: var(--ask-control); display: flex; flex-shrink: 0; flex-wrap: wrap; justify-content: flex-end; gap: 8px; padding: 16px 22px 18px; }

.mod-ask-enter-active {
  transition: opacity 180ms ease-out;
  .mod-dialog { transition: transform 320ms cubic-bezier(0.2, 0.9, 0.3, 1.05); }
}
.mod-ask-leave-active { transition: opacity 140ms ease-in; pointer-events: none; }
.mod-ask-enter-from { opacity: 0; .mod-dialog { transform: translateY(8px) scale(0.96); } }
.mod-ask-leave-to { opacity: 0; }
</style>
