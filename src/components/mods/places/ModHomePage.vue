<script setup lang="ts">
// 模组的一页占着首页。顶栏还是应用的，随时能从菜单里换回应用自己的首页
import { computed, onActivated, onBeforeUnmount, onDeactivated, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ModAvatar from '@/components/mods/manage/ModAvatar.vue'
import ModButton from '@/components/mods/manage/ModButton.vue'
import { providePage } from '@/components/mods/page/scene'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import type { ModPageTarget } from '@/modules/mods/types'
import { useModPlacesStore } from '@/stores/mods/places'
import { modNavigation } from '@/stores/mods/screen/navigation'
import { OpenedModPage } from '@/stores/mods/screen/pages'
import type { ContextMenuActionItem } from '@/utils/contextMenu'
import ModBarButtons from './ModBarButtons.vue'
import ModPageActions from './ModPageActions.vue'
import ModPageBody from './ModPageBody.vue'

const props = defineProps<{ modId: string, target: ModPageTarget }>()
const { t } = useI18n()
const places = useModPlacesStore()

const page = new OpenedModPage({ modId: props.modId, target: props.target, use: 'home' })
providePage(page)
onActivated(() => page.setShown(true))
onDeactivated(() => page.setShown(false))
onBeforeUnmount(() => page.close())

const mod = computed(() => page.mod)
const name = computed(() => mod.value?.manifest.name ?? '')
const title = computed(() => page.state.value.title || t('nav.home'))

const menu = ref({ open: false, x: 0, y: 0 })
const items = computed(() => [
  { id: 'refresh', label: t('home.refresh'), icon: 'refresh' },
  { id: 'settings', label: t('mods.home_settings'), icon: 'tune' },
  { id: 'own', label: t('mods.home_own'), icon: 'home' },
])
const WORK: Record<string, () => void> = {
  refresh: () => void page.load(),
  settings: () => modNavigation.value?.openModSettings(props.modId),
  own: () => void places.takeHomeBack(),
}

function openMenu(event: MouseEvent) {
  const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
  menu.value = { open: true, x: box.left, y: box.bottom + 6 }
}
</script>

<template>
  <div class="mod-home" :style="{ '--page-inset': `${page.inset}px` }">
    <header class="home-topbar" data-tauri-drag-region>
      <h1 class="title" data-tauri-drag-region>{{ title }}</h1>
      <ModPageActions :shown="3" />
      <ModBarButtons place="home.top" />
      <button v-if="mod" type="button" class="owner" :aria-label="t('mods.home_from', [name])" :title="t('mods.home_from', [name])" :aria-expanded="menu.open" @click="openMenu">
        <ModAvatar :manifest="mod.manifest" :size="26" />
        <span class="material-symbols-rounded" aria-hidden="true">expand_more</span>
      </button>
      <ContextMenu v-model:open="menu.open" :x="menu.x" :y="menu.y" :items="items" @click="(item: ContextMenuActionItem) => WORK[item.id ?? '']?.()" />
    </header>
    <div class="body">
      <ModPageBody :failure="t('mods.home_failed', [name])">
        <template #failed><ModButton @click="places.takeHomeBack()">{{ t('mods.home_own') }}</ModButton></template>
      </ModPageBody>
    </div>
  </div>
</template>

<style scoped lang="scss">
/* 层级要压过 .content-drag-strip，和应用自己的首页一样 */
.mod-home { position: relative; z-index: 2; min-height: 100%; padding: 0 12px 40px; }

.home-topbar {
  position: sticky;
  top: calc(-1 * var(--titlebar-height, 48px));
  z-index: 5;
  display: flex;
  align-items: center;
  gap: 4px;
  height: var(--titlebar-height, 48px);
  margin: calc(-1 * var(--titlebar-height, 48px)) -12px 0;
  padding: 0 calc(24px + var(--window-controls-width, 0px)) 0 24px;
  /* 渐隐玻璃底由 global.scss 统一绘制 */
}

.title {
  flex: 1;
  min-width: 0;
  margin: 0;
  overflow: hidden;
  font-size: var(--fs-title);
  font-weight: 700;
  letter-spacing: var(--tracking-title);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.owner {
  display: flex;
  align-items: center;
  flex-shrink: 0;
  gap: 2px;
  margin-left: 4px;
  padding: 4px 4px 4px 5px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--md-on-surface-variant);
  cursor: pointer;

  &:hover { background: var(--state-hover); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
  .material-symbols-rounded { font-size: 18px; }
}

.body { max-width: 1080px; margin: 0 auto; padding: 12px var(--page-inset) 0; }
</style>
