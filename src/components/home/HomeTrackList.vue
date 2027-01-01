<script setup lang="ts">
// 首页的歌曲列表：四行一列往右排，横向滑动看更多。和别的列表并排时收进一张卡片，每页一列。
// 单击或双击播放跟随设置；右键、菜单键和悬停按钮都能打开更多操作
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import GlidePill from '@/components/ui/GlidePill.vue'
import { useColumnWindow } from '@/components/home/useColumnWindow'
import { useScrollRow } from '@/composables/useScrollRow'
import { useTrackActivation } from '@/composables/useTrackActivation'
import type { HomeSectionState } from '@/modules/library/neteaseHome'
import { ensureRovingTabStop, moveRovingFocus, syncRovingTabStop } from '@/modules/layout/rovingFocus'
import { homeSectionFailureText } from '@/modules/search/neteaseFailure'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { formatTrackDuration } from '@/utils/timeFormat'

const props = defineProps<{
  title: string
  section: HomeSectionState
  /** 标题旁的补充说明 */
  note?: string
  /** 「更多」按钮文案；为空时不显示 */
  moreLabel?: string
  /** 不能整组播放的列表（最近播放、本地音乐）不显示「播放全部」 */
  single?: boolean
  /** 和别的列表并排，收进卡片 */
  boxed?: boolean
  /** 榜单：封面旁边写名次 */
  ranked?: boolean
}>()
const emit = defineEmits<{
  more: []
  retry: []
  play: [songs: TrackInfo[], index: number]
  songMenu: [event: MouseEvent, songs: TrackInfo[], index: number]
}>()

const { t } = useI18n()
const player = usePlayerStore()
const { onTrackClick, onTrackDoubleClick } = useTrackActivation()
const scrollerRef = ref<HTMLElement | null>(null)
const { canPrev, canNext, updateEdges, pageBy } = useScrollRow(scrollerRef)
const { rendered, grow, growAll } = useColumnWindow(scrollerRef, () => columns.value, () => props.boxed ? 1 : 4)

const songs = computed(() => props.section.songs)
watch(songs, () => ensureRovingTabStop(scrollerRef.value), { flush: 'post' })
const rowLimit = computed(() => props.boxed ? 5 : 4)
const rows = computed(() => Math.min(rowLimit.value, Math.max(1, songs.value.length)))
/** 歌不够铺满整行时，列数以歌曲为准，右边不空着 */
const columns = computed(() => Math.max(1, Math.ceil(songs.value.length / rows.value)))
const shownSongs = computed(() => songs.value.slice(0, rendered.value * rows.value))
const errorText = computed(() => {
  if (!props.section.error || props.section.hidden) return ''
  const failure = homeSectionFailureText(props.section.error)
  return t(failure.key, failure.params ?? {})
})

const isCurrent = (song: TrackInfo) => player.currentTrack?.id === song.id
const play = (index: number) => emit('play', songs.value, index)

function onScroll() {
  updateEdges()
  grow()
}

/** 方向键、Home、End 在已有的行里找下一个，键盘进来时先补齐 */
function onFocusIn(event: FocusEvent) {
  growAll()
  syncRovingTabStop(event)
}

/** 菜单键和 Shift+F10 在 macOS 上不会触发 contextmenu，由这里补发一个落在行内的 */
function openMenuFromKeyboard(event: KeyboardEvent) {
  const row = event.currentTarget as HTMLElement
  const rect = row.getBoundingClientRect()
  row.dispatchEvent(new MouseEvent('contextmenu', {
    bubbles: true, cancelable: true, clientX: rect.left + 48, clientY: rect.bottom - 8,
  }))
}

function onRowKeydown(event: KeyboardEvent, index: number) {
  if (event.target !== event.currentTarget) return
  if (event.key === 'Enter' || event.key === ' ') play(index)
  else if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) openMenuFromKeyboard(event)
  else return
  event.preventDefault()
  event.stopPropagation()
}
</script>

<template>
  <section class="home-tracks" :class="{ 'home-card-panel': boxed, ranked }" :style="{ '--rows': rows, '--filled': columns }" :aria-label="title">
    <header class="tracks-header">
      <h2 class="tracks-title">{{ title }}</h2>
      <span v-if="note" class="tracks-note">{{ note }}</span>
      <button v-if="moreLabel && songs.length" type="button" class="tracks-more" @click="emit('more')">
        {{ moreLabel }}<span class="material-symbols-rounded" aria-hidden="true">chevron_right</span>
      </button>
      <slot name="actions" />
      <div v-if="songs.length" class="tracks-tools">
        <button v-if="canPrev || canNext" type="button" :disabled="!canPrev" :aria-label="t('home.previous_page')" @click="pageBy(-1)">
          <span class="material-symbols-rounded">chevron_left</span>
        </button>
        <button v-if="canPrev || canNext" type="button" :disabled="!canNext" :aria-label="t('home.next_page')" @click="pageBy(1)">
          <span class="material-symbols-rounded">chevron_right</span>
        </button>
        <button v-if="!single" type="button" class="tracks-play" :title="t('player.play_all')" :aria-label="t('player.play_all')" @click="play(0)">
          <span class="material-symbols-rounded filled">play_arrow</span>
        </button>
      </div>
    </header>

    <div v-if="errorText" class="tracks-state" role="status">
      <span>{{ errorText }}</span>
      <button type="button" class="home-action" @click="emit('retry')">{{ t('player.retry') }}</button>
    </div>
    <div
      v-show="songs.length"
      ref="scrollerRef"
      class="tracks-grid"
      role="list"
      @scroll.passive="onScroll"
      @focusin="onFocusIn"
      @keydown="moveRovingFocus($event, { axis: 'vertical', stride: rows })"
    >
      <GlidePill />
      <div
        v-for="(song, index) in shownSongs"
        :key="song.playlistKey ?? `${song.id}:${index}`"
        class="home-track"
        data-rove
        data-glide
        role="listitem"
        :tabindex="index === 0 ? 0 : -1"
        :class="{ current: isCurrent(song), snap: index % rows === 0 }"
        :aria-current="isCurrent(song) || undefined"
        :aria-setsize="songs.length"
        :aria-posinset="index + 1"
        :aria-label="`${song.title} · ${song.artist}`"
        @click="onTrackClick($event, () => play(index))"
        @dblclick="onTrackDoubleClick($event, () => play(index))"
        @contextmenu="emit('songMenu', $event, songs, index)"
        @keydown="onRowKeydown($event, index)"
      >
        <button type="button" class="track-cover" tabindex="-1" :aria-label="t('player.play_track')" @click.stop="play(index)" @dblclick.stop>
          <span class="material-symbols-rounded" aria-hidden="true">music_note</span>
          <BilibiliCoverImage v-if="song.coverUrl" :src="song.coverUrl" :thumbnail="[96, 96]" loading="lazy" />
          <span class="track-veil" aria-hidden="true">
            <span v-if="isCurrent(song)" class="track-wave" :class="{ still: !player.isPlaying }"><i /><i /><i /></span>
            <span class="material-symbols-rounded filled">play_arrow</span>
          </span>
        </button>
        <span v-if="ranked" class="track-rank" :class="{ top: index < 3 }">{{ index + 1 }}</span>
        <span class="track-main">
          <span class="track-title" :title="song.title">{{ song.title }}</span>
          <span class="track-artist">{{ song.artist }}</span>
        </span>
        <span class="track-end">
          <span class="track-time">{{ song.durationMs > 0 ? formatTrackDuration(song.durationMs) : '' }}</span>
          <span class="track-actions" @click.stop @dblclick.stop>
            <button type="button" tabindex="-1" :title="t('player.play_next')" :aria-label="t('player.play_next')" @click="player.addToQueueNext(song)">
              <span class="material-symbols-rounded">queue_play_next</span>
            </button>
            <button type="button" tabindex="-1" :title="t('home.more')" :aria-label="t('home.more')" @click="emit('songMenu', $event, songs, index)">
              <span class="material-symbols-rounded">more_horiz</span>
            </button>
          </span>
        </span>
      </div>
      <!-- 还没滑到的列先空着，总宽度和吸附位置不变 -->
      <i v-for="column in columns - rendered" :key="`column-${rendered + column}`" class="column-gap" aria-hidden="true" />
    </div>
    <div v-if="section.loading && !songs.length" class="tracks-grid loading" :style="{ '--rows': rowLimit }" role="status" :aria-label="t('player.loading')">
      <div v-for="index in rowLimit * 4" :key="index" class="track-skeleton"><i /><b /></div>
    </div>
    <p v-else-if="!songs.length && !errorText" class="tracks-state">{{ t('home.no_recommendations') }}</p>
  </section>
</template>

<style scoped lang="scss">
@use './homeSection.scss' as section;
@use '@/styles/restingRow' as row;

.home-tracks { --cols: 1; --column-gap: 20px; container-type: inline-size; min-width: 0; }

.home-card-panel {
  padding: 14px 14px 10px;
  border-radius: var(--radius-xl);
  background: var(--md-surface-container-lowest);

  .tracks-header { margin: 0 4px 8px; }
  .tracks-title { font-size: calc(16px * var(--text-scale)); }
}

.tracks-header { @include section.header; }
.tracks-title { @include section.title; }
.tracks-more { @include section.more; }
.tracks-tools { @include section.pager; }

/* 放不下时先收说明文字，标题留全 */
.tracks-note {
  flex: 0 1000 auto;
  min-width: 0;
  overflow: hidden;
  font-size: var(--fs-12);
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--md-on-surface-variant);
}

.tracks-tools .tracks-play {
  margin-left: 4px;
  background: color-mix(in srgb, var(--md-primary) 14%, transparent);
  color: var(--md-primary);
  &:hover:not(:disabled) { background: var(--md-primary); color: var(--md-on-primary); }
}

/* 深色下最低一层比页面底色还暗，卡片改用高一层 */
:global(.dark-theme .home-tracks.home-card-panel) { background: var(--md-surface-container-low); }

/* ---------- 横向滑动的多行列表 ---------- */
.tracks-grid {
  --min-cols: var(--cols);
  position: relative;
  display: grid;
  grid-template-rows: repeat(var(--rows), var(--row-height));
  grid-auto-flow: column;
  --shown: min(var(--cols), max(var(--filled, 1), var(--min-cols)));
  grid-auto-columns: calc((100% - (var(--shown) - 1) * var(--column-gap)) / var(--shown));
  column-gap: var(--column-gap);
  @include row.resting-row;
  overscroll-behavior-x: contain;
  scroll-snap-type: x mandatory;
  scrollbar-width: none;
  &::-webkit-scrollbar { display: none; }
  &.loading { overflow: hidden; }
}
@container (min-width: 560px) { .tracks-grid { --cols: 2; } }
@container (min-width: 880px) { .tracks-grid { --cols: 3; } }
/* 只有三四首歌时也不让一首歌拉满整行 */
@container (min-width: 1280px) { .tracks-grid { --cols: 4; --min-cols: 3; } }

.home-track {
  position: relative;
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
  padding: 0 10px 0 6px;
  border-radius: var(--radius-md);
  cursor: default;

  &.snap { scroll-snap-align: start; }
  &.current .track-title { color: var(--md-primary); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.column-gap { grid-row: 1 / -1; scroll-snap-align: start; }

.track-cover {
  position: relative;
  display: grid;
  place-items: center;
  flex: 0 0 44px;
  height: 44px;
  overflow: hidden;
  border-radius: 11px;
  background: var(--md-surface-container-highest);
  color: var(--md-on-surface-variant);
  transition: transform 300ms var(--spring-pop);

  > .material-symbols-rounded { font-size: 20px; opacity: 0.4; }
  :deep(img) { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
  &:active { transform: scale(0.92); }
}

.track-veil {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  background: rgb(0 0 0 / 0.42);
  color: #fff;
  opacity: 0;
  transition: opacity 150ms ease-out;

  > * { grid-area: 1 / 1; transition: opacity 150ms ease-out, transform 280ms var(--spring-pop); }
  .material-symbols-rounded { font-size: 26px; opacity: 0; transform: scale(0.6); }

  .current & { opacity: 1; }
  .home-track:hover & {
    opacity: 1;
    .material-symbols-rounded { opacity: 1; transform: none; }
    .track-wave { opacity: 0; }
  }
}

.track-wave {
  display: flex;
  align-items: center;
  gap: 3px;
  height: 16px;

  i {
    width: 3px;
    height: 100%;
    border-radius: 2px;
    background: #fff;
    animation: track-wave 880ms ease-in-out infinite alternate;
    &:nth-child(2) { animation-duration: 620ms; }
    &:nth-child(3) { animation-duration: 740ms; }
  }
  &.still i { animation-play-state: paused; }
}
@keyframes track-wave { from { transform: scaleY(0.3); } to { transform: scaleY(1); } }

.track-rank {
  flex: 0 0 22px;
  font-size: var(--fs-14);
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  text-align: center;
  color: var(--md-on-surface-variant);
  opacity: 0.7;
  &.top { color: var(--md-primary); opacity: 1; }
}

.track-main { display: flex; flex: 1; flex-direction: column; min-width: 0; }

.track-title, .track-artist { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.track-title { font-size: var(--fs-14); font-weight: 600; line-height: 1.45; transition: color 200ms ease-out; }
.track-artist { font-size: var(--fs-12); line-height: 1.45; color: var(--md-on-surface-variant); }

/* 时长和操作按钮叠在同一格，悬停时互换，行宽不变 */
.track-end {
  display: grid;
  align-items: center;
  justify-items: end;
  > * { grid-area: 1 / 1; transition: opacity 150ms ease-out, transform 280ms var(--spring-soft); }
}

/* 变透明的元素会叠到同一格的按钮上面，不让它接收点击，否则点按钮等于点这一行 */
.track-time { font-size: var(--fs-12); font-variant-numeric: tabular-nums; color: var(--md-on-surface-variant); pointer-events: none; }

.track-actions {
  position: relative;
  z-index: 1;
  display: flex;
  opacity: 0;
  transform: translateX(8px);

  button {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border-radius: 50%;
    color: var(--md-on-surface-variant);
    transition: background 150ms ease-out, color 150ms ease-out;

    /* 按下时只缩图标，按钮的点击范围不变 */
    .material-symbols-rounded { font-size: 20px; transition: transform 240ms var(--spring-pop); }
    &:hover { background: var(--state-hover); color: var(--md-on-surface); }
    &:active .material-symbols-rounded { transform: scale(0.86); }
  }
}

.home-track:hover {
  .track-actions { opacity: 1; transform: none; }
  .track-time { opacity: 0; }
}

.track-skeleton {
  display: flex;
  align-items: center;
  gap: 12px;
  padding-left: 6px;
  animation: track-pulse 1.3s ease-in-out infinite alternate;

  i, b { background: color-mix(in srgb, var(--md-on-surface) 8%, transparent); }
  i { width: 44px; height: 44px; border-radius: 11px; }
  b { width: 46%; height: 12px; border-radius: 6px; }
}
@keyframes track-pulse { from { opacity: 0.5; } to { opacity: 1; } }

.tracks-state { @include section.failure; }
p.tracks-state { color: var(--md-on-surface-variant); }
.home-action { @include section.action; }
</style>
