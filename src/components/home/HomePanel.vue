<script setup lang="ts">
// 从首页右上角按钮下面展开的面板；不用居中弹窗，展开后首页仍然看得见
import { nextTick, ref, watch } from 'vue'
import { useEscapeClose } from '@/composables/useEscapeClose'

const open = defineModel<boolean>('open', { required: true })
defineProps<{ title: string }>()

const panelRef = ref<HTMLElement | null>(null)
let opener: Element | null = null

useEscapeClose(() => open.value, () => { open.value = false })

// 面板挂在 body 末尾，打开时把焦点带进来，关掉再还给原来的按钮，键盘才能接着用
watch(open, async isOpen => {
  if (isOpen) opener = document.activeElement
  await nextTick()
  if (isOpen) panelRef.value?.focus({ preventScroll: true })
  else if (opener instanceof HTMLElement) opener.focus({ preventScroll: true })
})
</script>

<template>
  <Teleport to="body">
    <Transition name="home-panel">
      <div v-if="open" class="home-panel-overlay" @click.self="open = false">
        <section ref="panelRef" class="home-panel" role="dialog" tabindex="-1" :aria-label="title">
          <header class="home-panel-header">
            <h3>{{ title }}</h3>
            <slot name="actions" />
          </header>
          <div class="home-panel-body"><slot /></div>
        </section>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped lang="scss">
/* 遮罩只负责点外面关闭，不压暗：调整栏目时要看着首页的变化 */
.home-panel-overlay {
  position: fixed;
  inset: 0;
  z-index: 400;
}

.home-panel {
  position: absolute;
  top: calc(var(--titlebar-height, 48px) + 6px);
  right: calc(24px + var(--window-controls-width, 0px));
  display: flex;
  flex-direction: column;
  width: 340px;
  max-width: calc(100vw - 48px);
  max-height: min(620px, calc(100vh - var(--titlebar-height, 48px) - var(--mini-player-height) - 28px));
  overflow: hidden;
  border: 1px solid var(--hairline);
  border-radius: var(--radius-lg);
  background: var(--clean-dialog-surface);
  box-shadow: 0 12px 40px rgb(0 0 0 / 0.22), 0 2px 8px rgb(0 0 0 / 0.1);
  transform-origin: top right;
  outline: none;
}

.home-panel-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-shrink: 0;
  height: 42px;
  padding: 0 8px 0 14px;
  border-bottom: 1px solid var(--hairline);

  h3 { font-size: var(--fs-14); font-weight: 650; }
}

.home-panel-body {
  min-height: 0;
  padding: 6px;
  overflow-y: auto;
  overscroll-behavior: contain;
}

/* 开合都走 transition，连点按钮时从当前状态反向，不会闪 */
.home-panel-enter-active, .home-panel-leave-active {
  transition: opacity 180ms var(--ease-decelerate);
  .home-panel { transition: transform 200ms var(--ease-emphasized-decel); }
}
.home-panel-leave-active { transition-duration: 120ms; }
.home-panel-enter-from, .home-panel-leave-to {
  opacity: 0;
  .home-panel { transform: translateY(-6px) scale(0.98); }
}
</style>
