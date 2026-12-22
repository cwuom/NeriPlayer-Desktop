<script setup lang="ts">
import { ref, computed, onMounted, onUnmounted } from 'vue'
import { usePlayerStore } from '@/stores/player'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { useLanStore } from '@/stores/lan'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from './BilibiliCoverImage.vue'
import EditableRangeValue from './ui/EditableRangeValue.vue'
import { muteToggledVolume, wheelAdjustedVolume } from '@/utils/volume'
import { useHoverPopover } from '@/composables/useHoverPopover'
import { useProgressBarFill } from '@/composables/useProgressBarFill'
import { getTrackCoverUrl } from '@/utils/trackCover'
import { formatTimeMs as formatTime } from '@/utils/timeFormat'
import { useEscapeClose } from '@/composables/useEscapeClose'
import { useShuffleModeButton } from '@/composables/useShuffleModeButton'
import ShuffleModeIcon from './player/ShuffleModeIcon.vue'
import { useToastStore } from '@/stores/toast'
import { closeDesktopLyricsWindow, desktopLyricsOpen, openDesktopLyricsWindow } from '@/modules/desktopLyrics/bridge'

type CoverSnapshot = {
  rect: { left: number; top: number; width: number; height: number }
  borderRadius: string
  src: string
}

// 切歌时整个组件会重建，要跨切歌保留的面板和菜单放在 MiniPlayerPanels 里
const emit = defineEmits<{
  expand: []
  toggleQueue: []
  toggleListenTogether: []
  openTrackMenu: [event: MouseEvent]
}>()
const props = withDefaults(defineProps<{
  coverHiddenByFlip?: boolean
  coverFallbackSrc?: string
}>(), {
  coverHiddenByFlip: false,
  coverFallbackSrc: '',
})
const player = usePlayerStore()
const shuffleMode = useShuffleModeButton()
const lt = useListenTogetherStore()
const lan = useLanStore()
const { t } = useI18n()
const toast = useToastStore()

async function toggleDesktopLyrics() {
  try {
    if (desktopLyricsOpen.value) await closeDesktopLyricsWindow()
    else await openDesktopLyricsWindow()
  } catch {
    toast.error(t('player.desktop_lyrics_failed'))
  }
}

// 播放条够宽时音量条直接摆在右边，图标用来静音；窄了才收进悬停弹层，图标改成展开弹层
const VOLUME_INLINE_MIN_WIDTH = 760
const barRef = ref<HTMLDivElement>()
const volumeInline = ref(true)
let barObserver: ResizeObserver | null = null
const showVolumeSlider = ref(false)
const volumeWrapRef = ref<HTMLDivElement>()
const volumeHover = useHoverPopover(volumeWrapRef, {
  isOpen: () => showVolumeSlider.value,
  open: () => { showVolumeSlider.value = true },
  close: () => { showVolumeSlider.value = false },
  canOpen: () => !volumeInline.value,
})
function toggleVolumeSlider() {
  showVolumeSlider.value = !showVolumeSlider.value
}
function onVolumeButton() {
  if (volumeInline.value) void player.setVolume(muteToggledVolume(player.volume))
  else volumeHover.click(toggleVolumeSlider)
}
function updateVolumeLayout(width: number) {
  volumeInline.value = width >= VOLUME_INLINE_MIN_WIDTH
  if (volumeInline.value) showVolumeSlider.value = false
}

// 进度条拖拽
const isDraggingProgress = ref(false)
const dragRatio = ref(0)
const progressTrackRef = ref<HTMLDivElement>()

// 悬浮时间提示
const isHoveringProgress = ref(false)
const hoverRatio = ref(0)
const hoverX = ref(0) // tooltip 的绝对 X 位置（相对于 progress-track）

const displayProgress = computed(() =>
  isDraggingProgress.value ? dragRatio.value : player.interpolatedProgress
)
const progressFillRef = ref<HTMLDivElement>()
const progressThumbRef = ref<HTMLDivElement>()

// 进度逐帧变化，直接写样式：放进模板绑定会让整个迷你播放器每帧重渲染；
// 只在移动满一个物理像素时才写，见 useProgressBarFill
useProgressBarFill({
  track: progressTrackRef,
  fill: progressFillRef,
  thumb: progressThumbRef,
  progress: () => displayProgress.value,
})

/** 悬浮位置对应的时间（ms） */
const hoverTimeMs = computed(() => {
  const ratio = isDraggingProgress.value ? dragRatio.value : hoverRatio.value
  return ratio * player.durationMs
})

const hoverTimeFormatted = computed(() => formatTime(hoverTimeMs.value))

/** 是否显示 tooltip（悬浮或拖拽中且有有效时长） */
const showTooltip = computed(() =>
  (isHoveringProgress.value || isDraggingProgress.value) && player.durationMs > 0
)

function onProgressPointerDown(e: PointerEvent) {
  e.stopPropagation()
  isDraggingProgress.value = true
  const el = progressTrackRef.value!
  el.setPointerCapture(e.pointerId)
  updateDragRatio(e)
}

function onProgressPointerMove(e: PointerEvent) {
  updateHoverPosition(e)
  if (!isDraggingProgress.value) return
  updateDragRatio(e)
}

function onProgressPointerUp(e: PointerEvent) {
  if (!isDraggingProgress.value) return
  updateDragRatio(e)
  player.seekTo(dragRatio.value * player.durationMs)
  isDraggingProgress.value = false
  progressTrackRef.value?.releasePointerCapture(e.pointerId)
}

function onProgressMouseEnter() {
  isHoveringProgress.value = true
}

function onProgressMouseLeave() {
  isHoveringProgress.value = false
}

function updateHoverPosition(e: PointerEvent) {
  const el = progressTrackRef.value!
  const rect = el.getBoundingClientRect()
  const ratio = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width))
  hoverRatio.value = ratio
  hoverX.value = e.clientX - rect.left
}

function updateDragRatio(e: PointerEvent) {
  const el = progressTrackRef.value!
  const rect = el.getBoundingClientRect()
  dragRatio.value = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width))
}

const volumeIcon = computed(() => {
  if (player.volume === 0) return 'volume_off'
  if (player.volume < 0.5) return 'volume_down'
  return 'volume_up'
})

const volumePercent = computed(() => Math.round(player.volume * 100))
function onVolumeWheel(event: WheelEvent) {
  const next = wheelAdjustedVolume(player.volume, event.deltaY)
  if (next !== player.volume) void player.setVolume(next)
}

function handleMiniPlayerPointerDown(e: PointerEvent) {
  if (!showVolumeSlider.value) return
  const target = e.target as Node | null
  if (target && volumeWrapRef.value?.contains(target)) return
  showVolumeSlider.value = false
}

onMounted(() => {
  document.addEventListener('pointerdown', handleMiniPlayerPointerDown, true)
  const bar = barRef.value
  if (!bar) return
  updateVolumeLayout(bar.clientWidth)
  barObserver = new ResizeObserver(entries => updateVolumeLayout(entries[0]?.contentRect.width ?? 0))
  barObserver.observe(bar)
})

onUnmounted(() => {
  barObserver?.disconnect()
  document.removeEventListener('pointerdown', handleMiniPlayerPointerDown, true)
})

useEscapeClose(() => showVolumeSlider.value, () => { showVolumeSlider.value = false })

/** 当前播放时间（ms），拖拽时用拖拽位置 */
const currentTimeMs = computed(() =>
  isDraggingProgress.value
    ? dragRatio.value * player.durationMs
    : player.interpolatedProgress * player.durationMs
)

const currentTimeFormatted = computed(() => formatTime(currentTimeMs.value))
const durationFormatted = computed(() => formatTime(player.durationMs))
const miniTrackKey = computed(() => (
  player.currentTrack?.playlistKey || player.currentTrack?.id || 'empty'
))

const displayCoverUrl = computed(() => {
  const queuedTrack = player.queue.find(track => (
    player.currentTrack?.playlistKey
      ? track.playlistKey === player.currentTrack.playlistKey
      : track.id === player.currentTrack?.id
  ))
  return props.coverFallbackSrc
    || getTrackCoverUrl(player.currentTrack)
    || getTrackCoverUrl(queuedTrack)
    || ''
})
const coverRef = ref<HTMLDivElement>()

function getCoverSnapshot(): CoverSnapshot | null {
  const el = coverRef.value
  const src = displayCoverUrl.value
  if (!el || !src) return null
  const rect = el.getBoundingClientRect()
  return {
    rect: {
      left: rect.left,
      top: rect.top,
      width: rect.width,
      height: rect.height,
    },
    borderRadius: getComputedStyle(el).borderRadius,
    src,
  }
}

defineExpose({
  getCoverSnapshot,
})
</script>

<template>
  <div ref="barRef" class="mini-player">
    <!-- 走带键 -->
    <div class="mp-transport">
      <button class="mp-ctrl-btn" :title="t('tray.previous')" :aria-label="t('tray.previous')" @click="player.previous()">
        <span class="material-symbols-rounded filled">skip_previous</span>
      </button>
      <button
        class="mp-play-btn"
        :title="player.isPlaying ? t('tray.pause') : t('tray.play')"
        :aria-label="player.isPlaying ? t('tray.pause') : t('tray.play')"
        :disabled="player.isLoadingAudio"
        @click="player.togglePlayPause()"
      >
        <transition name="mp-icon">
          <span
            v-if="player.isLoadingAudioSlow"
            class="material-symbols-rounded mp-icon-abs spinning"
            key="loading"
          >progress_activity</span>
          <span
            v-else
            class="material-symbols-rounded mp-icon-abs filled"
            :key="player.isPlaying ? 'p' : 'r'"
          >{{ player.isPlaying ? 'pause' : 'play_arrow' }}</span>
        </transition>
      </button>
      <button class="mp-ctrl-btn" :title="t('tray.next')" :aria-label="t('tray.next')" @click="player.next()">
        <span class="material-symbols-rounded filled">skip_next</span>
      </button>
      <button
        class="mp-ctrl-btn small"
        :class="{ active: shuffleMode.mode.value !== 'off' }"
        :title="shuffleMode.label.value"
        :aria-label="shuffleMode.label.value"
        :aria-pressed="shuffleMode.mode.value !== 'off'"
        @click="shuffleMode.cycle()"
      >
        <ShuffleModeIcon
          :mode="shuffleMode.mode.value"
          :badge="shuffleMode.badge.value"
          :searching="shuffleMode.searching.value"
          :playing="player.isPlaying"
        />
      </button>
      <button
        class="mp-ctrl-btn small"
        :class="{ active: player.repeatMode !== 'off' }"
        :title="t('shortcuts.repeat')"
        :aria-label="t('shortcuts.repeat')"
        @click="player.toggleRepeatMode()"
      >
        <span class="material-symbols-rounded">{{ player.repeatMode === 'one' ? 'repeat_one' : 'repeat' }}</span>
      </button>
    </div>

    <!-- 正在播放：封面、歌名与进度 -->
    <div class="mp-now" @contextmenu="emit('openTrackMenu', $event)">
      <button
        type="button"
        class="mp-cover-button"
        :title="t('tray.open_now_playing')"
        :aria-label="t('tray.open_now_playing')"
        @click="emit('expand')"
      >
        <div ref="coverRef" class="mp-cover" :class="{ 'mp-cover-hidden': props.coverHiddenByFlip }">
          <BilibiliCoverImage
            v-if="displayCoverUrl"
            :src="displayCoverUrl"
            class="mp-cover-img"
          >
            <span class="material-symbols-rounded filled" style="font-size: 20px; opacity: 0.6">music_note</span>
          </BilibiliCoverImage>
          <span
            v-else
            class="material-symbols-rounded filled"
            style="font-size: 20px; opacity: 0.6"
          >music_note</span>
        </div>
      </button>
      <div class="mp-main">
        <transition name="mp-meta-swap" mode="out-in">
          <div :key="miniTrackKey" class="mp-meta" @click="emit('expand')">
            <span class="mp-title">{{ player.currentTrack?.title || t('player.not_playing') }}</span>
            <span v-if="player.currentTrack?.artist" class="mp-artist">{{ player.currentTrack.artist }}</span>
          </div>
        </transition>
        <div class="mp-seek">
          <span class="mp-time">{{ player.durationMs > 0 ? currentTimeFormatted : '--:--' }}</span>
          <div
            ref="progressTrackRef"
            class="progress-track"
            :class="{ dragging: isDraggingProgress, hovering: isHoveringProgress }"
            @pointerdown="onProgressPointerDown"
            @pointermove="onProgressPointerMove"
            @pointerup="onProgressPointerUp"
            @pointercancel="onProgressPointerUp"
            @mouseenter="onProgressMouseEnter"
            @mouseleave="onProgressMouseLeave"
            @click.stop
          >
            <div class="progress-rail"><div ref="progressFillRef" class="progress-fill" /></div>
            <div ref="progressThumbRef" class="progress-thumb-track"><span class="progress-thumb" /></div>
            <!-- 悬浮时间提示 -->
            <div
              v-if="showTooltip"
              class="progress-tooltip"
              :style="{ left: `${hoverX}px` }"
            >{{ hoverTimeFormatted }}</div>
          </div>
          <span class="mp-time end">{{ player.durationMs > 0 ? durationFormatted : '--:--' }}</span>
        </div>
      </div>
    </div>

    <!-- 工具与音量 -->
    <div class="mp-right">
      <button
        class="mp-tool-btn mp-tool-lyrics"
        :class="{ active: desktopLyricsOpen }"
        :title="t('player.desktop_lyrics')"
        :aria-label="t('player.desktop_lyrics')"
        :aria-pressed="desktopLyricsOpen"
        @click="toggleDesktopLyrics"
      >
        <span class="material-symbols-rounded" :class="{ filled: desktopLyricsOpen }">lyrics</span>
      </button>
      <button
        class="mp-tool-btn mp-tool-together"
        :class="{ active: lt.isConnected || lan.active }"
        :title="t('listen_together.title')"
        :aria-label="t('listen_together.title')"
        @click="emit('toggleListenTogether')"
      >
        <span class="material-symbols-rounded">{{ lt.isConnected || lan.active ? 'radar' : 'group' }}</span>
      </button>
      <button
        class="mp-tool-btn"
        :title="t('player.queue')"
        :aria-label="t('player.queue')"
        @click="emit('toggleQueue')"
      >
        <span class="material-symbols-rounded">queue_music</span>
      </button>
      <div
        ref="volumeWrapRef"
        class="mp-volume-wrap"
        @pointerenter="volumeHover.pointerEnter"
        @pointerleave="volumeHover.pointerLeave"
      >
        <button
          class="mp-tool-btn"
          :class="{ active: showVolumeSlider }"
          :aria-label="volumeInline ? t('shortcuts.mute') : t('player.volume')"
          :aria-expanded="volumeInline ? undefined : showVolumeSlider"
          @click="onVolumeButton"
          @wheel.prevent="onVolumeWheel"
        >
          <span class="material-symbols-rounded">{{ volumeIcon }}</span>
        </button>
        <Transition name="mp-popover">
          <div v-if="volumeInline || showVolumeSlider" class="mp-volume" :class="{ 'mp-volume-popover': !volumeInline }">
            <input
              type="range"
              min="0"
              max="1"
              step="0.01"
              :value="player.volume"
              class="mp-volume-slider"
              :aria-label="t('player.volume')"
              :style="{ background: `linear-gradient(to right, var(--md-primary) ${volumePercent}%, var(--md-surface-container-highest) ${volumePercent}%)` }"
              @input="player.setVolume(parseFloat(($event.target as HTMLInputElement).value))"
              @wheel.prevent="onVolumeWheel"
            />
            <EditableRangeValue
              :model-value="player.volume"
              class="mp-volume-label"
              :min="0"
              :max="1"
              :step="0.01"
              :input-scale="100"
              :input-width="32"
              :display-value="`${volumePercent}`"
              input-suffix="%"
              :aria-label="t('player.volume')"
              @update:model-value="player.setVolume($event)"
            />
          </div>
        </Transition>
      </div>
      <button class="mp-tool-btn mp-tool-expand" :title="t('tray.open_now_playing')" :aria-label="t('tray.open_now_playing')" @click="emit('expand')">
        <span class="material-symbols-rounded">keyboard_arrow_up</span>
      </button>
    </div>
  </div>
</template>

<style scoped lang="scss">
/* 一行排完：走带键靠着侧栏，歌曲和进度居中，工具与音量在右 */
.mini-player {
  position: fixed;
  bottom: 0;
  left: var(--sidebar-width, 228px);
  right: 0;
  z-index: 100;
  display: grid;
  grid-template-columns: minmax(max-content, 1fr) minmax(0, 620px) minmax(max-content, 1fr);
  align-items: center;
  gap: 20px;
  height: var(--mini-player-height, 64px);
  padding: 0 14px;
  background: var(--clean-sidebar, var(--md-surface-container-low));
  box-shadow: 0 -1px 0 var(--hairline);
  container-type: inline-size;
  backdrop-filter: blur(18px) saturate(1.04);
  transition: transform 320ms cubic-bezier(0.22, 1, 0.36, 1), opacity 220ms ease, backdrop-filter 320ms ease,
              left 260ms var(--ease-emphasized);
}

/* ---------- 走带键 ---------- */
.mp-transport {
  display: flex;
  align-items: center;
  gap: 2px;
}

.mp-ctrl-btn,
.mp-tool-btn {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 32px;
  height: 32px;
  border-radius: var(--radius-sm);
  color: var(--md-on-surface-variant);
  transition: color var(--duration-short), background var(--duration-short);

  .material-symbols-rounded { font-size: 20px; }

  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  &:active { background: var(--state-pressed); }
  &.active { color: var(--md-primary); }
}

.mp-ctrl-btn {
  color: var(--md-on-surface);
  .material-symbols-rounded { font-size: 24px; }

  &.small {
    color: var(--md-on-surface-variant);
    .material-symbols-rounded { font-size: 19px; }
    &.active { color: var(--md-primary); }
  }
}

.mp-play-btn {
  position: relative;
  width: 42px;
  height: 34px;
  margin: 0 2px;
  overflow: hidden;
  border-radius: var(--radius-md);
  background: var(--md-primary);
  color: var(--md-on-primary);
  transition: background var(--duration-short), opacity var(--duration-short);

  .material-symbols-rounded { font-size: 25px; }

  &:hover { background: color-mix(in srgb, var(--md-on-surface) 14%, var(--md-primary)); }
  &:active { background: color-mix(in srgb, var(--md-on-surface) 24%, var(--md-primary)); }
  &:disabled { opacity: 0.5; }
}

// 绝对定位图标，新旧同时存在，消除 out-in 空白间隙
.mp-icon-abs {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
}

/* ---------- 正在播放 ---------- */
.mp-now {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}

.mp-cover-button {
  position: relative;
  flex-shrink: 0;
  border-radius: var(--radius-cover);

  &::after {
    content: 'open_in_full';
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    border-radius: inherit;
    background: rgb(0 0 0 / 0.5);
    color: #fff;
    font-family: 'Material Symbols Rounded';
    font-feature-settings: 'liga';
    font-size: 18px;
    opacity: 0;
    transition: opacity var(--duration-short);
  }

  &:hover::after { opacity: 1; }
}

.mp-cover {
  display: grid;
  place-items: center;
  width: 44px;
  height: 44px;
  overflow: hidden;
  border-radius: var(--radius-cover);
  background: var(--md-surface-variant);
  box-shadow: inset 0 0 0 1px var(--hairline);
  transition: opacity 220ms ease;
}

.mp-cover-hidden { opacity: 0; }

.mp-cover-img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  border-radius: inherit;
}

.mp-main {
  flex: 1;
  min-width: 0;
}

.mp-meta {
  display: flex;
  align-items: baseline;
  gap: 8px;
  min-width: 0;
  line-height: 1.5;
  cursor: pointer;
}

.mp-title,
.mp-artist {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.mp-title { flex: 0 1 auto; font-size: var(--fs-13); font-weight: 650; }
.mp-artist { flex: 0 2 auto; font-size: var(--fs-12); color: var(--md-on-surface-variant); }

.mp-seek {
  display: flex;
  align-items: center;
  gap: 10px;
}

.mp-time {
  flex: 0 0 auto;
  min-width: 34px;
  font-family: var(--font-mono);
  font-size: var(--fs-10);
  line-height: 1.4;
  color: var(--md-on-surface-variant);
  font-variant-numeric: tabular-nums;

  &.end { text-align: right; }
}

/* 进度条：细轨道，指针标出当前位置；上下留出比轨道高得多的可点区域 */
.progress-track {
  position: relative;
  flex: 1;
  height: 16px;
  cursor: pointer;
  touch-action: none;
}

.progress-rail {
  position: absolute;
  inset: 6px 0 auto;
  height: 4px;
  overflow: hidden;
  border-radius: 2px;
  background: color-mix(in srgb, var(--md-on-surface) 13%, transparent);
}

/* 进度逐帧变化：填充用 scaleX、指针用 translateX，只走合成层，不触发布局 */
.progress-fill {
  position: absolute;
  inset: 0;
  background: var(--md-primary);
  transform: scaleX(0);
  transform-origin: left center;
  pointer-events: none;
}

.progress-thumb-track {
  position: absolute;
  inset: 0;
  pointer-events: none;
}

.progress-thumb {
  position: absolute;
  left: 0;
  top: 50%;
  width: var(--needle-width);
  height: 10px;
  border-radius: 2px;
  background: var(--md-on-surface);
  transform: translate(-50%, -50%);
  transition: height var(--duration-short) var(--ease-standard);

  .progress-track.hovering &,
  .progress-track.dragging & { height: 16px; }
}

/* 时间提示 tooltip */
.progress-tooltip {
  position: absolute;
  bottom: calc(100% + 4px);
  transform: translateX(-50%);
  padding: 2px 7px;
  border-radius: var(--radius-xs);
  background: var(--md-inverse-surface, #313033);
  color: var(--md-inverse-on-surface, #F4EFF4);
  font-family: var(--font-mono);
  font-size: var(--fs-11);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  pointer-events: none;
  animation: tooltip-fade-in 100ms var(--ease-decelerate);
}

@keyframes tooltip-fade-in {
  from { opacity: 0; transform: translateX(-50%) translateY(4px); }
  to { opacity: 1; transform: translateX(-50%) translateY(0); }
}

/* ---------- 工具与音量 ---------- */
.mp-right {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 2px;
}

.mp-volume-wrap {
  position: relative;
  display: flex;
  align-items: center;
}

.mp-volume {
  display: flex;
  align-items: center;
  gap: 8px;
  padding-left: 4px;
}

.mp-volume-popover {
  position: absolute;
  right: 0;
  bottom: 42px;
  z-index: 10;
  padding: 10px 12px;
  border: 1px solid var(--hairline);
  border-radius: var(--radius-md);
  background: var(--md-surface-container-high);
  box-shadow: var(--shadow-2);
}

.mp-popover-enter-from,
.mp-popover-leave-to { opacity: 0; transform: translateY(6px); }

.mp-popover-enter-active,
.mp-popover-leave-active {
  transition: opacity 140ms var(--ease-decelerate), transform 140ms var(--ease-decelerate);
}

/* 横向滑条，右端最响；与进度条同一种指针 */
.mp-volume-slider {
  appearance: none;
  width: 88px;
  height: 4px;
  border-radius: 2px;
  outline: none;
  cursor: pointer;

  &::-webkit-slider-thumb {
    appearance: none;
    width: 5px;
    height: 14px;
    border-radius: 2px;
    background: var(--md-on-surface);
    cursor: pointer;
  }

  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 6px; }
}

.mp-volume-label {
  width: 30px;
  font-family: var(--font-mono);
  font-size: var(--fs-10);
  color: var(--md-on-surface-variant);
  font-variant-numeric: tabular-nums;
  text-align: right;
  white-space: nowrap;
}

/* 窄窗口：先收起次要按钮，保证歌曲信息与主控件不被挤压 */
@container (max-width: 900px) {
  .mp-tool-expand { display: none; }
}

@container (max-width: 680px) {
  .mp-ctrl-btn.small,
  .mp-tool-lyrics,
  .mp-tool-together { display: none; }
}

@container (max-width: 520px) {
  .mp-time { display: none; }
}

.spinning { animation: spin 1s linear infinite; }

@keyframes spin { to { transform: rotate(360deg); } }

/* 图标切换动画 */
.mp-icon-enter-active {
  transition: transform 150ms var(--ease-decelerate), opacity 100ms var(--ease-decelerate);
}
.mp-icon-leave-active {
  transition: transform 80ms var(--ease-accelerate), opacity 60ms var(--ease-accelerate);
}
.mp-icon-enter-from { transform: scale(0.5); opacity: 0; }
.mp-icon-leave-to { transform: scale(0.5); opacity: 0; }

.mp-meta-swap-enter-active,
.mp-meta-swap-leave-active { transition: opacity 180ms ease; }
.mp-meta-swap-enter-from,
.mp-meta-swap-leave-to { opacity: 0; }
</style>
