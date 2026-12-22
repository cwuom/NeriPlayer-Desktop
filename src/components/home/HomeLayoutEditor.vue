<script setup lang="ts">
// 首页栏目编辑器：设置页和首页右上角的「调整栏目」共用
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import HomeLayoutList from './HomeLayoutList.vue'
import { defaultHomeLayout, isDefaultHomeLayout } from '@/modules/home/homeLayout'
import { useSettingsStore } from '@/stores/settings'

const settings = useSettingsStore()
const { t } = useI18n()
const announcement = ref('')
const mode = computed(() => settings.internationalizationEnabled ? 'international' : 'domestic')
const customized = computed(() => !isDefaultHomeLayout(settings.homeLayout))

function reset() {
  settings.homeLayout = defaultHomeLayout()
  announcement.value = t('home.layout.reset_done')
}
</script>

<template>
  <div class="layout-editor">
    <!-- 两种模式的栏目不同，切换后整份换掉，拖拽状态不会串 -->
    <HomeLayoutList :key="mode" :group="mode" :label="t('settings.home_layout')" @announce="announcement = $event" />
    <div class="layout-reset" :class="{ shown: customized }" :inert="!customized">
      <div><button type="button" :disabled="!settings.isHydrated" @click="reset">{{ t('home.layout.reset') }}</button></div>
    </div>
    <span class="visually-hidden" aria-live="polite">{{ announcement }}</span>
  </div>
</template>

<style scoped lang="scss">
.layout-editor { min-width: 0; }

/* 没改过时整行收起，不留空白 */
.layout-reset {
  display: grid;
  grid-template-rows: 0fr;
  opacity: 0;
  transition: grid-template-rows 220ms var(--ease-emphasized), opacity var(--duration-medium);

  &.shown { grid-template-rows: 1fr; opacity: 1; }
  > div { min-height: 0; overflow: hidden; }

  button {
    height: 28px;
    padding: 0 10px;
    margin-top: 4px;
    border-radius: var(--radius-sm);
    font-size: var(--fs-12);
    color: var(--md-on-surface-variant);
    transition: background var(--duration-short), color var(--duration-short);

    &:hover:not(:disabled) { background: var(--state-hover); color: var(--md-on-surface); }
    &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
  }
}

.visually-hidden {
  position: absolute;
  width: 1px;
  height: 1px;
  margin: -1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
</style>
