<script setup lang="ts">
// 顶栏上模组的按钮。place 是 home.top、library.top、explore.top、player.top，
// 或者 playlist.top、album.top、artist.top，这时 subject 是正在看的那一个
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ModIconView from '@/components/mods/ModIconView.vue'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import { splitButtons, subjectOf, type PlacedButton } from '@/modules/mods/places/bars'
import { useModPlacesStore } from '@/stores/mods/places'
import { describeSong } from '@/stores/mods/songs'
import { usePlayerStore } from '@/stores/player'
import type { ContextMenuActionItem } from '@/utils/contextMenu'

const props = defineProps<{ place: string, subject?: unknown }>()
/** 多了就收进菜单，应用自己的按钮不会被挤走 */
const MOST_SHOWN = 2

const { t } = useI18n()
const places = useModPlacesStore()
const player = usePlayerStore()
const split = computed(() => splitButtons(places.buttons(props.place), MOST_SHOWN))

function press(button: PlacedButton) {
  const playing = props.place === 'player.top' && player.currentTrack ? describeSong(player.currentTrack) : undefined
  places.press(button, subjectOf(props.place, props.subject ?? playing))
}

const menu = ref({ open: false, x: 0, y: 0 })
const items = computed(() => split.value.rest.map((button, index) => ({ id: String(index), label: button.title, shortcut: button.badge || undefined })))
const hinted = computed(() => split.value.rest.some(button => button.badge != null))

function openMenu(event: MouseEvent) {
  const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
  menu.value = { open: true, x: box.left, y: box.bottom + 6 }
}
</script>

<template>
  <button
    v-for="button in split.visible"
    :key="`${button.modId}/${button.id}`"
    type="button"
    class="mod-bar-button"
    :aria-label="button.title"
    :title="button.title"
    @click="press(button)"
  >
    <ModIconView v-if="button.icon" :icon="button.icon" :size="20" />
    <span v-else class="material-symbols-rounded">extension</span>
    <span v-if="button.badge != null" class="badge" :class="{ dot: !button.badge }">{{ button.badge.slice(0, 4) }}</span>
  </button>
  <template v-if="split.rest.length">
    <button type="button" class="mod-bar-button" :aria-label="t('mods.page_title')" :title="t('mods.page_title')" :aria-expanded="menu.open" @click="openMenu">
      <span class="material-symbols-rounded">extension</span>
      <span v-if="hinted" class="badge dot" />
    </button>
    <ContextMenu v-model:open="menu.open" :x="menu.x" :y="menu.y" :items="items" @click="(item: ContextMenuActionItem) => press(split.rest[Number(item.id)])" />
  </template>
</template>

<style scoped lang="scss">
.mod-bar-button {
  position: relative;
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 36px;
  height: 36px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: none;
  /* 播放页的顶栏在封面背景上，颜色跟着外面走 */
  color: var(--mod-bar-ink, var(--md-on-surface-variant));
  cursor: pointer;
  transition: background 150ms ease-out, transform 260ms var(--spring-pop);

  .material-symbols-rounded { font-size: 20px; }
  &:hover { background: color-mix(in srgb, currentColor 12%, transparent); }
  &:active { transform: scale(0.88); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.badge {
  position: absolute;
  top: 2px;
  right: 1px;
  min-width: 15px;
  height: 15px;
  padding: 0 4px;
  border-radius: 8px;
  background: var(--md-error);
  color: var(--md-on-error);
  font-size: var(--fs-10);
  font-weight: 700;
  line-height: 15px;
  text-align: center;
  pointer-events: none;
}

.dot { top: 7px; right: 7px; min-width: 7px; width: 7px; height: 7px; padding: 0; }
</style>
