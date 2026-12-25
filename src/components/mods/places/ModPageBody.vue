<script setup lang="ts">
// 一页的内容，连同载入中、没打开和已经关掉的样子。外面要先调用 providePage
import { computed, nextTick, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import TrackContextMenu from '@/components/TrackContextMenu.vue'
import ModButton from '@/components/mods/manage/ModButton.vue'
import PageBlocks from '@/components/mods/page/PageBlocks.vue'
import { usePageScene } from '@/components/mods/page/scene'
import { useDelayedFlag } from '@/composables/useDelayedFlag'
import { failureText } from '@/modules/mods/manage/failureText'
import type { PageBlock } from '@/modules/mods/page/model'
import { tellModText } from '@/stores/mods/screen/pages'

const props = defineProps<{
  /** 只画其中一部分时由外面给，例如卡片 */
  blocks?: PageBlock[]
  /** 没打开时写什么，默认是“这一页没能打开” */
  failure?: string
}>()

const SLOW_AFTER_MS = 300
const { t } = useI18n()
const { page, songMenu } = usePageScene()
const state = computed(() => page.state.value)
const slow = useDelayedFlag(computed(() => state.value.loading && !state.value.ready), SLOW_AFTER_MS)
const reason = computed(() => (state.value.error ? tellModText(failureText(state.value.error, 'mods.browse_failed')) : ''))
const shown = computed(() => props.blocks ?? state.value.blocks)

const menuRef = ref<InstanceType<typeof TrackContextMenu> | null>(null)
// 第一次右键才把菜单放进来，等它挂好了再打开
watch(songMenu, async (asked) => {
  await nextTick()
  if (asked) menuRef.value?.open(asked.event, asked.track)
})
</script>

<template>
  <div class="mod-page-body">
    <div v-if="!page.available.value" class="page-state" role="status">
      <span class="material-symbols-rounded" aria-hidden="true">extension_off</span>
      <p>{{ t('mods.page_gone') }}</p>
    </div>
    <template v-else-if="state.ready">
      <div v-if="state.error" class="page-banner" role="alert">
        <span>{{ reason }}</span>
        <ModButton @click="page.load()">{{ t('player.retry') }}</ModButton>
        <button type="button" class="dismiss" :aria-label="t('common.close')" @click="page.dismissError()">
          <span class="material-symbols-rounded">close</span>
        </button>
      </div>
      <PageBlocks :blocks="shown" />
    </template>
    <div v-else-if="state.error" class="page-state" role="alert">
      <span class="material-symbols-rounded" aria-hidden="true">error</span>
      <strong>{{ failure ?? t('mods.page_failed') }}</strong>
      <p>{{ reason }}</p>
      <div class="page-state-actions"><ModButton strong @click="page.load()">{{ t('player.retry') }}</ModButton><slot name="failed" /></div>
    </div>
    <div v-else-if="slow" class="page-state" role="status" :aria-label="t('common.loading')"><span class="page-ring" /></div>
    <TrackContextMenu v-if="songMenu" ref="menuRef" @play="songMenu.play()" />
  </div>
</template>

<style scoped lang="scss">
.mod-page-body {
  --page-ink: var(--md-on-surface);
  --page-ink-soft: var(--md-on-surface-variant);
  min-width: 0;
  color: var(--page-ink);
  user-select: none;
  -webkit-user-select: none;
}

.page-state {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  min-height: 240px;
  padding: 24px;
  color: var(--page-ink-soft);
  font-size: var(--fs-13);
  text-align: center;
  overflow-wrap: anywhere;

  > .material-symbols-rounded { font-size: 40px; opacity: 0.7; }
  strong { color: var(--page-ink); font-size: var(--fs-15); }
  p { max-width: 460px; margin: 0; line-height: 1.6; }
}

.page-state-actions { display: flex; flex-wrap: wrap; justify-content: center; gap: 10px; margin-top: 10px; }

.page-banner {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-bottom: 12px;
  padding: 9px 10px 9px 16px;
  border-radius: var(--radius-md);
  background: var(--md-error-container);
  color: var(--md-on-error-container);
  font-size: var(--fs-13);

  > span { flex: 1; min-width: 0; overflow-wrap: anywhere; }
}

.dismiss {
  display: grid;
  place-items: center;
  padding: 4px;
  border: 0;
  border-radius: 50%;
  background: none;
  color: inherit;
  cursor: pointer;
  .material-symbols-rounded { font-size: 18px; }
}

.page-ring {
  width: 30px;
  height: 30px;
  border: 3px solid var(--md-primary);
  border-top-color: transparent;
  border-radius: 50%;
  animation: page-body-ring 0.9s linear infinite;
}

@keyframes page-body-ring { to { transform: rotate(360deg); } }
</style>
