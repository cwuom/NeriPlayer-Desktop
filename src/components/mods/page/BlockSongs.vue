<script setup lang="ts">
// 一组歌：竖着的列表、几行一列横着排的，或者四首一页的
import { computed, ref } from 'vue'
import { useRenderWindow } from '@/components/server/useRenderWindow'
import { useScrollRow } from '@/composables/useScrollRow'
import { useTrackActivation } from '@/composables/useTrackActivation'
import type { SongsBlock } from '@/modules/mods/page/model'
import { MAX_PAGED_SONGS } from '@/modules/mods/page/tree'
import { disabledReason, playOrExplain } from '@/modules/mods/source/playable'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import { formatTrackDuration } from '@/utils/timeFormat'
import PageMore from './PageMore.vue'
import PagePictureView from './PagePictureView.vue'
import PageShelfNav from './PageShelfNav.vue'
import { usePageScene } from './scene'

const props = defineProps<{ block: SongsBlock }>()
const PAGE_ROWS = 4
const player = usePlayerStore()
const { page, songMenu } = usePageScene()
const { onTrackClick, onTrackDoubleClick } = useTrackActivation()

const songs = computed(() => (props.block.paged ? props.block.items.slice(0, MAX_PAGED_SONGS) : props.block.items))
const rows = computed(() => (props.block.paged ? PAGE_ROWS : props.block.rows))
const { visibleItems, hasMore, sentinel } = useRenderWindow(() => songs.value, () => props.block.key)
const rowRef = ref<HTMLElement | null>(null)
const { canPrev, canNext, updateEdges, page: turn } = useScrollRow(rowRef)

/** 脚本写了点击就交给它，没写时从这一首开始放这一组 */
function play(track: TrackInfo, index: number) {
  const { action, items } = props.block
  if (action) page.act(action, index)
  else playOrExplain([...items], track, reason => useToastStore().show(reason, 'info'), player.playAll)
}
function openMenu(event: MouseEvent, track: TrackInfo, index: number) {
  songMenu.value = { event, track, play: () => play(track, index) }
}
const isCurrent = (track: TrackInfo) => player.currentTrack?.id === track.id
</script>

<template>
  <div class="page-songs">
    <PageShelfNav v-if="rows" :can-prev="canPrev" :can-next="canNext" @turn="turn" />
    <div
      ref="rowRef"
      :class="rows ? 'shelf' : 'column'"
      :style="rows ? { gridTemplateRows: `repeat(${Math.min(rows, songs.length)}, auto)` } : undefined"
      @scroll.passive="updateEdges"
    >
      <div
        v-for="(track, index) in visibleItems"
        :key="`${track.id}/${index}`"
        class="song"
        :class="{ active: isCurrent(track), disabled: disabledReason(track) }"
        role="button"
        tabindex="0"
        :title="disabledReason(track) || undefined"
        :aria-disabled="!!disabledReason(track) || undefined"
        @click="onTrackClick($event, () => play(track, index))"
        @dblclick="onTrackDoubleClick($event, () => play(track, index))"
        @keydown.enter.self="play(track, index)"
        @contextmenu.prevent.stop="openMenu($event, track, index)"
      >
        <span v-if="block.numbered" class="number">{{ index + 1 }}</span>
        <span class="cover"><PagePictureView :src="track.coverUrl || null" /></span>
        <span class="words">
          <span class="title">{{ track.title }}</span>
          <span class="artist">
            <span v-for="badge in track.modInfo?.badges ?? []" :key="badge.text" class="badge" :class="badge.tone">{{ badge.text }}</span>{{ track.artist }}
          </span>
        </span>
        <span v-if="isCurrent(track)" class="material-symbols-rounded now" aria-hidden="true">{{ player.isPlaying ? 'graphic_eq' : 'pause' }}</span>
        <span v-if="track.durationMs" class="time">{{ formatTrackDuration(track.durationMs) }}</span>
      </div>
      <div v-if="hasMore" ref="sentinel" />
      <PageMore v-else-if="block.paging && !block.paged" :block-key="block.key" :paging="block.paging" :sideways="!!rows" />
    </div>
  </div>
</template>

<style scoped lang="scss">
@use './shelf.scss' as shelf;

.page-songs { position: relative; min-width: 0; }

.shelf {
  @include shelf.row;
  grid-auto-columns: minmax(min(86%, 300px), 1fr);
  gap: 2px 16px;
}

.song {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
  padding: 6px 10px;
  border-radius: var(--radius-md);
  cursor: pointer;
  transition: background var(--duration-short);

  &:hover { background: color-mix(in srgb, var(--md-on-surface) 6%, transparent); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.column .song { margin: 0 -10px; }
.disabled { opacity: 0.45; }
.active .title { color: var(--md-primary); font-weight: 600; }

.number { flex-shrink: 0; width: 26px; color: var(--page-ink-soft); font-size: var(--fs-13); text-align: center; font-variant-numeric: tabular-nums; }
.cover { position: relative; flex-shrink: 0; width: 42px; height: 42px; border-radius: var(--radius-sm); }
.words { display: flex; flex: 1; flex-direction: column; min-width: 0; }
.title, .artist { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.title { font-size: var(--fs-14); line-height: 1.45; }
.artist { color: var(--page-ink-soft); font-size: var(--fs-12); line-height: 1.45; }
.time { flex-shrink: 0; color: var(--page-ink-soft); font-size: var(--fs-12); font-variant-numeric: tabular-nums; }
.now { flex-shrink: 0; color: var(--md-primary); font-size: 19px; }

.badge {
  margin-right: 5px;
  padding: 0 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--md-primary) 14%, transparent);
  color: var(--md-primary);
  font-size: var(--fs-10);
  font-weight: 600;
}
</style>
