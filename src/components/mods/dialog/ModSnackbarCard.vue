<script setup lang="ts">
// 屏幕底部的一条提示。鼠标停在上面，或者应用正在问权限时，先不计时
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import ModIconView from '@/components/mods/ModIconView.vue'
import { modConsents } from '@/stores/mods/screen/dialogs'
import type { OpenSnackbar } from '@/stores/mods/screen/notices'
import { useToastStore } from '@/stores/toast'

const props = defineProps<{ open: OpenSnackbar }>()
const { t } = useI18n()
const toasts = useToastStore()
const { snackbar } = props.open

const held = ref(false)
const paused = computed(() => held.value || modConsents.open.value.length > 0)
let left = snackbar.millis
let since = 0
let timer: ReturnType<typeof setTimeout> | undefined

function run() {
  since = Date.now()
  timer = setTimeout(() => props.open.finish('timeout'), left)
}

function hold() {
  if (!since) return
  clearTimeout(timer)
  left = Math.max(0, left - (Date.now() - since))
}
watch(paused, stopped => { if (stopped) hold(); else run() }, { immediate: true })
onBeforeUnmount(() => clearTimeout(timer))
</script>

<template>
  <div class="mod-snackbar" :style="{ '--toasts': toasts.messages.length }">
    <div class="card" :class="snackbar.tone" role="status" @mouseenter="held = true" @mouseleave="held = false" @focusin="held = true" @focusout="held = false">
      <ModIconView v-if="snackbar.icon" class="icon" :icon="snackbar.icon" :size="21" />
      <span class="words"><small>{{ open.modName }}</small><span class="text">{{ snackbar.text }}</span></span>
      <button v-if="snackbar.action" type="button" class="action" @click="open.finish('action')">{{ snackbar.action }}</button>
      <button type="button" class="close" :aria-label="t('common.close')" @click="open.finish('dismissed')"><span class="material-symbols-rounded">close</span></button>
    </div>
  </div>
</template>

<style scoped lang="scss">
/* 和应用自己的提示在同一个地方，有它们时往上让 */
.mod-snackbar {
  position: fixed;
  right: 24px;
  bottom: calc(var(--mini-player-height, 76px) + 20px + var(--toasts) * 54px);
  left: calc(24px + var(--sidebar-width, 0px));
  z-index: 9500;
  display: flex;
  justify-content: center;
  pointer-events: none;
}

.card {
  --tone: var(--md-inverse-primary);
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 280px;
  max-width: 520px;
  padding: 10px 10px 10px 16px;
  border-radius: var(--radius-lg);
  background: var(--md-inverse-surface);
  box-shadow: var(--shadow-3);
  color: var(--md-inverse-on-surface);
  font-size: var(--fs-14);
  pointer-events: auto;
}

.success { --tone: hsl(140, 50%, 55%); }
.warning { --tone: hsl(42, 90%, 55%); }
.error { --tone: hsl(4, 85%, 66%); }
.card:not(.normal) { box-shadow: var(--shadow-3), inset 4px 0 0 var(--tone); }

.icon { color: var(--tone); }
.words { display: flex; flex: 1; flex-direction: column; min-width: 0; line-height: 1.4; }
small { overflow: hidden; font-size: var(--fs-11); opacity: 0.7; text-overflow: ellipsis; white-space: nowrap; }
.text { display: -webkit-box; overflow: hidden; -webkit-box-orient: vertical; -webkit-line-clamp: 3; overflow-wrap: anywhere; }

button { flex-shrink: 0; border: 0; background: none; color: inherit; font-family: inherit; cursor: pointer; }
button:focus-visible { outline: 2px solid var(--tone); outline-offset: -1px; }
.action { padding: 6px 12px; border-radius: var(--radius-full); color: var(--tone); font-size: var(--fs-13); font-weight: 650; }
.close { display: grid; place-items: center; padding: 6px; border-radius: 50%; opacity: 0.7; }
.close .material-symbols-rounded { font-size: 18px; }

.mod-snack-enter-active, .mod-snack-leave-active { transition: opacity 200ms ease-out, transform 280ms var(--spring-soft); }
.mod-snack-enter-from, .mod-snack-leave-to { opacity: 0; transform: translateY(16px); }
</style>
