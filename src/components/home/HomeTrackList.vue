<script setup lang="ts">
// 首页的歌曲列表：桌面密度的表格行。容器够宽时歌名、歌手、专辑各占一列，窄时歌手并到歌名下面。
// 单击或双击播放跟随设置；右键、菜单键和悬停按钮都能打开更多操作
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import { useTrackActivation } from '@/composables/useTrackActivation'
import type { HomeSectionState } from '@/modules/library/neteaseHome'
import { moveRovingFocus, syncRovingTabStop } from '@/modules/layout/rovingFocus'
import { homeSectionFailureText } from '@/modules/search/neteaseFailure'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { formatTrackDuration } from '@/utils/timeFormat'

const props = defineProps<{
  title: string
  section: HomeSectionState
  /** 标题旁的补充说明，如日期 */
  note?: string
  /** 「更多」按钮文案；为空时不显示 */
  moreLabel?: string
  /** 不能整组播放的列表（最近播放、本地音乐）不显示「播放全部」 */
  single?: boolean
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

const ROWS_PER_PAGE = 8
const COLUMN_MIN_WIDTH = 560
const page = ref(0)
const wide = ref(false)
const rootRef = ref<HTMLElement | null>(null)
let observer: ResizeObserver | null = null

const songs = computed(() => props.section.songs)
const pageCount = computed(() => Math.max(1, Math.ceil(songs.value.length / ROWS_PER_PAGE)))
const offset = computed(() => page.value * ROWS_PER_PAGE)
const rows = computed(() => songs.value.slice(offset.value, offset.value + ROWS_PER_PAGE))
const errorText = computed(() => {
  if (!props.section.error || props.section.hidden) return ''
  const failure = homeSectionFailureText(props.section.error)
  return t(failure.key, failure.params ?? {})
})
// 翻到不满一页时保持高度，下面的栏目不跟着跳
const bodyStyle = computed(() => pageCount.value > 1 ? { minHeight: `calc(var(--row-height) * ${ROWS_PER_PAGE})` } : undefined)

// 最近播放每放一首就更新一次，翻到后面点歌时不能跳回第一页；推荐换了一批才回到开头
watch(songs, () => {
  if (!props.single || page.value >= pageCount.value) page.value = 0
})
onMounted(() => {
  if (!rootRef.value) return
  wide.value = rootRef.value.clientWidth >= COLUMN_MIN_WIDTH
  observer = new ResizeObserver(entries => { wide.value = (entries[0]?.contentRect.width ?? 0) >= COLUMN_MIN_WIDTH })
  observer.observe(rootRef.value)
})
onBeforeUnmount(() => observer?.disconnect())

const isCurrent = (song: TrackInfo) => player.currentTrack?.id === song.id
const play = (index: number) => emit('play', songs.value, index)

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
  <section ref="rootRef" class="home-tracks" :class="{ wide }" :aria-label="title">
    <header class="tracks-header">
      <h2 class="tracks-title">{{ title }}</h2>
      <span v-if="note" class="tracks-note">{{ note }}</span>
      <button v-if="moreLabel && songs.length" type="button" class="tracks-more" @click="emit('more')">
        {{ moreLabel }}<span class="material-symbols-rounded" aria-hidden="true">chevron_right</span>
      </button>
      <slot name="actions" />
      <div v-if="songs.length" class="tracks-tools">
        <button v-if="pageCount > 1" type="button" :disabled="page === 0" :aria-label="t('home.previous_page')" @click="page--">
          <span class="material-symbols-rounded">chevron_left</span>
        </button>
        <button v-if="pageCount > 1" type="button" :disabled="page >= pageCount - 1" :aria-label="t('home.next_page')" @click="page++">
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
    <Transition name="tracks-page" mode="out-in">
      <div
        v-if="rows.length"
        :key="`page-${page}`"
        class="tracks-body"
        role="list"
        :style="bodyStyle"
        @focusin="syncRovingTabStop"
        @keydown="moveRovingFocus($event, { axis: 'vertical' })"
      >
        <div
          v-for="(song, index) in rows"
          :key="song.playlistKey ?? `${song.id}:${index}`"
          class="home-track"
          data-rove
          role="listitem"
          :tabindex="index === 0 ? 0 : -1"
          :class="{ current: isCurrent(song) }"
          :aria-current="isCurrent(song) || undefined"
          :aria-label="`${song.title} · ${song.artist}`"
          @click="onTrackClick($event, () => play(offset + index))"
          @dblclick="onTrackDoubleClick($event, () => play(offset + index))"
          @contextmenu="emit('songMenu', $event, songs, offset + index)"
          @keydown="onRowKeydown($event, offset + index)"
        >
          <span class="track-index">
            <span v-if="isCurrent(song) && player.isPlaying" class="track-wave" aria-hidden="true"><i /><i /><i /></span>
            <span v-else class="track-number">{{ offset + index + 1 }}</span>
            <button type="button" class="track-play" tabindex="-1" :aria-label="t('player.play_track')" @click.stop="play(offset + index)">
              <span class="material-symbols-rounded filled">play_arrow</span>
            </button>
          </span>
          <span class="track-cover">
            <span class="material-symbols-rounded" aria-hidden="true">music_note</span>
            <BilibiliCoverImage v-if="song.coverUrl" :src="song.coverUrl" :thumbnail="[72, 72]" loading="lazy" />
          </span>
          <span class="track-main">
            <span class="track-title" :title="song.title">{{ song.title }}</span>
            <span v-if="!wide" class="track-artist">{{ song.artist }}</span>
          </span>
          <span v-if="wide" class="track-artist" :title="song.artist">{{ song.artist }}</span>
          <span v-if="wide" class="track-album" :title="song.album">{{ song.album }}</span>
          <span class="track-end">
            <span class="track-time">{{ song.durationMs > 0 ? formatTrackDuration(song.durationMs) : '' }}</span>
            <span class="track-actions">
              <button type="button" tabindex="-1" :title="t('player.play_next')" :aria-label="t('player.play_next')" @click.stop="player.addToQueueNext(song)" @dblclick.stop>
                <span class="material-symbols-rounded">queue_play_next</span>
              </button>
              <button type="button" tabindex="-1" :title="t('home.more')" :aria-label="t('home.more')" @click="emit('songMenu', $event, songs, offset + index)" @dblclick.stop>
                <span class="material-symbols-rounded">more_horiz</span>
              </button>
            </span>
          </span>
        </div>
      </div>
      <div v-else-if="section.loading" class="tracks-body" role="status" :aria-label="t('player.loading')">
        <div v-for="index in ROWS_PER_PAGE" :key="index" class="track-skeleton" :style="{ '--row': index }"><i /><b /></div>
      </div>
      <p v-else-if="!errorText" class="tracks-state">{{ t('home.no_recommendations') }}</p>
    </Transition>
  </section>
</template>

<style scoped lang="scss">
@use './homeSection.scss' as section;

.home-tracks { min-width: 0; }

.tracks-header { @include section.header; }
.tracks-title { @include section.title; }
.tracks-more { @include section.more; }
.tracks-tools { @include section.pager; }

/* 放不下时先收日期，标题留全 */
.tracks-note {
  flex: 0 1000 auto;
  min-width: 0;
  margin-left: 6px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
}

.tracks-tools .tracks-play {
  margin-left: 2px;
  color: var(--md-primary);
  &:hover:not(:disabled) { color: var(--md-primary); }
}

.tracks-body { border-top: 1px solid var(--hairline); }

.home-track {
  position: relative;
  display: grid;
  grid-template-columns: 26px 34px minmax(0, 1fr) auto;
  align-items: center;
  gap: 12px;
  height: var(--row-height);
  padding: 0 6px 0 4px;
  border-radius: var(--radius-sm);
  cursor: default;
  transition: background var(--duration-short) var(--ease-standard);

  .wide & { grid-template-columns: 26px 34px minmax(0, 5fr) minmax(0, 3fr) minmax(0, 3fr) auto; }

  /* 指针：正在播放的这一行 */
  &::before {
    content: '';
    position: absolute;
    left: 0;
    top: 10px;
    bottom: 10px;
    width: var(--needle-width);
    border-radius: 2px;
    background: var(--md-primary);
    transform: scaleY(0);
    transition: transform 240ms var(--ease-emphasized);
  }

  &.current::before { transform: none; }
  &.current .track-title { color: var(--md-primary); }
  &:hover { background: var(--state-hover); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.track-index {
  display: grid;
  place-items: center;
  height: 100%;
  font-family: var(--font-mono);
  font-size: var(--fs-11);
  font-variant-numeric: tabular-nums;
  color: var(--md-on-surface-variant);

  > * { grid-area: 1 / 1; transition: opacity var(--duration-short); }
}

.track-play {
  display: grid;
  place-items: center;
  width: 26px;
  height: 100%;
  color: var(--md-on-surface);
  opacity: 0;

  .material-symbols-rounded { font-size: 20px; }
}

.home-track:hover {
  .track-play { opacity: 1; }
  .track-number, .track-wave { opacity: 0; }
}

.track-wave {
  display: flex;
  align-items: flex-end;
  gap: 2px;
  height: 12px;

  i {
    width: 2px;
    height: 100%;
    background: var(--md-primary);
    transform-origin: bottom;
    animation: track-wave 900ms ease-in-out infinite alternate;
    &:nth-child(2) { animation-duration: 620ms; }
    &:nth-child(3) { animation-duration: 760ms; }
  }
}
@keyframes track-wave { from { transform: scaleY(0.25); } to { transform: scaleY(1); } }

.track-cover {
  position: relative;
  display: grid;
  place-items: center;
  width: 34px;
  height: 34px;
  overflow: hidden;
  border-radius: var(--radius-xs);
  background: var(--md-surface-container-highest);

  .material-symbols-rounded { font-size: 18px; opacity: 0.4; }
  :deep(img) { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
}

.track-main { display: flex; flex-direction: column; min-width: 0; }

.track-title,
.track-artist,
.track-album {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.track-title {
  font-size: var(--fs-13);
  font-weight: 550;
  line-height: 1.4;
  transition: color var(--duration-short);
}

.track-artist,
.track-album { font-size: var(--fs-12); line-height: 1.4; color: var(--md-on-surface-variant); }
.track-album { opacity: 0.8; }

/* 时长和操作按钮叠在同一格，悬停时互换，行宽不变 */
.track-end {
  display: grid;
  align-items: center;
  justify-items: end;
  min-width: 58px;
  > * { grid-area: 1 / 1; transition: opacity var(--duration-short); }
}

.track-time {
  font-family: var(--font-mono);
  font-size: var(--fs-11);
  font-variant-numeric: tabular-nums;
  color: var(--md-on-surface-variant);
}

.track-actions {
  display: flex;
  opacity: 0;

  button {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: var(--radius-sm);
    color: var(--md-on-surface-variant);
    transition: background var(--duration-short), color var(--duration-short);

    .material-symbols-rounded { font-size: 18px; }
    &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  }
}

.home-track:hover {
  .track-actions { opacity: 1; }
  .track-time { opacity: 0; }
}

.track-skeleton {
  display: flex;
  align-items: center;
  gap: 12px;
  height: var(--row-height);
  padding-left: 40px;
  opacity: calc(1.05 - var(--row) * 0.12);

  i, b { background: color-mix(in srgb, var(--md-on-surface) 8%, transparent); border-radius: var(--radius-xs); }
  i { width: 34px; height: 34px; }
  b { width: calc(38% + var(--row) * 3%); height: 10px; }
}

.tracks-state { @include section.failure; }
p.tracks-state { color: var(--md-on-surface-variant); }
.home-action { @include section.action; }

.tracks-page-enter-active { transition: opacity 160ms var(--ease-decelerate); }
.tracks-page-leave-active { transition: opacity 90ms var(--ease-accelerate); }
.tracks-page-enter-from, .tracks-page-leave-to { opacity: 0; }

@media (prefers-reduced-motion: reduce) {
  .home-track::before { transition: none; }
  .track-wave i { animation: none; transform: scaleY(0.7); }
}
</style>
