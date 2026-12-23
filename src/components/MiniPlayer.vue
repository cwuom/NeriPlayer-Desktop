<script setup lang="ts">
import { ref, computed, watch, onBeforeUnmount } from 'vue'
import { usePlayerStore } from '@/stores/player'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { useLanStore } from '@/stores/lan'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from './BilibiliCoverImage.vue'
import EditableRangeValue from './ui/EditableRangeValue.vue'
import { blurAfterDrag, muteToggledVolume, wheelAdjustedVolume } from '@/utils/volume'
import { useProgressBarFill } from '@/composables/useProgressBarFill'
import { getTrackCoverUrl } from '@/utils/trackCover'
import { formatTimeMs as formatTime, nextSecondMs } from '@/utils/timeFormat'
import { useShuffleModeButton } from '@/composables/useShuffleModeButton'
import { snapshotCover, type CoverSnapshot } from '@/modules/layout/coverFlight'
import { useLikedSongsStore } from '@/stores/likedSongs'
import PlayPauseGlyph from './player/PlayPauseGlyph.vue'
import ShuffleModeIcon from './player/ShuffleModeIcon.vue'
import { useToastStore } from '@/stores/toast'
import { closeDesktopLyricsWindow, desktopLyricsOpen, openDesktopLyricsWindow } from '@/modules/desktopLyrics/bridge'

// 面板和菜单放在 MiniPlayerPanels 里
const emit = defineEmits<{
  expand: []
  toggleQueue: []
  toggleListenTogether: []
  openTrackMenu: [event: MouseEvent]
}>()
const props = withDefaults(defineProps<{ coverFallbackSrc?: string }>(), { coverFallbackSrc: '' })
const player = usePlayerStore()
const shuffleMode = useShuffleModeButton()
const lt = useListenTogetherStore()
const lan = useLanStore()
const { t } = useI18n()
const toast = useToastStore()
const likedSongs = useLikedSongsStore()
const isFavorite = computed(() => likedSongs.isTrackLiked(player.currentTrack, true))

async function toggleDesktopLyrics() {
  try {
    if (desktopLyricsOpen.value) await closeDesktopLyricsWindow()
    else await openDesktopLyricsWindow()
  } catch {
    toast.error(t('player.desktop_lyrics_failed'))
  }
}

// 进度条拖拽
const isDraggingProgress = ref(false)
const dragRatio = ref(0)
let dragPointerId: number | null = null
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
const progressBar = useProgressBarFill({
  track: progressTrackRef,
  fill: progressFillRef,
  thumb: progressThumbRef,
  progress: () => displayProgress.value,
})
// 本组件只有进度条和时间随播放变化，播放时钟可以睡到其中一个该变的时刻
onBeforeUnmount(player.addPositionView(positionMs => Math.min(
  progressBar.nextChangeMs(positionMs, player.durationMs),
  nextSecondMs(positionMs),
)))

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
  dragPointerId = e.pointerId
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
  endProgressDrag()
}

function endProgressDrag() {
  isDraggingProgress.value = false
  const el = progressTrackRef.value
  if (dragPointerId !== null && el?.hasPointerCapture(dragPointerId)) el.releasePointerCapture(dragPointerId)
  dragPointerId = null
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

const toggleMute = () => void player.setVolume(muteToggledVolume(player.volume))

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

// 切歌时歌名和封面往切的方向走：下一首从右边进来，上一首从左边进来
const SETTLE_MS = 420
const direction = ref<'next' | 'prev'>('next')
const settling = ref(false)
let settleTimer: ReturnType<typeof setTimeout> | null = null
watch([miniTrackKey, () => player.queueIndex], ([key, index], [previousKey, previousIndex]) => {
  if (index !== previousIndex) direction.value = index < previousIndex ? 'prev' : 'next'
  if (key === previousKey) return
  // 拖到一半换了歌：这个位置是给上一首选的，松手时不能拿去跳新歌
  endProgressDrag()
  // 进度从上一首的位置滑回开头，不是一闪归零
  settling.value = true
  if (settleTimer) clearTimeout(settleTimer)
  settleTimer = setTimeout(() => { settling.value = false }, SETTLE_MS)
}, { flush: 'pre' })
onBeforeUnmount(() => { if (settleTimer) clearTimeout(settleTimer) })

defineExpose({
  coverElement: () => coverRef.value ?? null,
  getCoverSnapshot: (): CoverSnapshot | null => snapshotCover(coverRef.value ?? null),
})
</script>

<template>
  <div class="mini-player">
    <!-- 进度贴着上沿，平时是一条细线，指针靠近才变粗并出现圆点 -->
    <div
      ref="progressTrackRef"
      class="progress-track"
      :class="{ dragging: isDraggingProgress, hovering: isHoveringProgress, settling }"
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
      <Transition name="progress-tooltip">
        <div v-if="showTooltip" class="progress-tooltip" :style="{ left: `${hoverX}px` }">{{ hoverTimeFormatted }}</div>
      </Transition>
    </div>

    <div class="mp-body">
      <!-- 左：封面 + 歌曲信息 -->
      <div class="mp-left">
        <button
          type="button"
          class="mp-now"
          :title="t('tray.open_now_playing')"
          :aria-label="t('tray.open_now_playing')"
          @click="emit('expand')"
          @contextmenu="emit('openTrackMenu', $event)"
        >
          <span ref="coverRef" class="mp-cover">
            <span class="material-symbols-rounded filled mp-cover-empty" aria-hidden="true">music_note</span>
            <Transition :name="`mp-cover-${direction}`">
              <BilibiliCoverImage v-if="displayCoverUrl" :key="displayCoverUrl" :src="displayCoverUrl" class="mp-cover-img" />
            </Transition>
            <span class="mp-cover-expand" aria-hidden="true"><span class="material-symbols-rounded">keyboard_arrow_up</span></span>
          </span>
          <span class="mp-info">
            <Transition :name="`mp-meta-${direction}`">
              <span :key="miniTrackKey" class="mp-meta">
                <span class="mp-title">{{ player.currentTrack?.title || t('player.not_playing') }}</span>
                <span v-if="player.currentTrack?.artist" class="mp-artist">{{ player.currentTrack.artist }}</span>
              </span>
            </Transition>
          </span>
        </button>
        <button
          class="mp-tool-btn mp-like"
          :class="{ liked: isFavorite }"
          :title="t('library.liked_songs')"
          :aria-label="t('library.liked_songs')"
          :aria-pressed="isFavorite"
          @click="likedSongs.requestToggleTrack(player.currentTrack)"
        >
          <span class="material-symbols-rounded" :class="{ filled: isFavorite }">favorite</span>
        </button>
      </div>

      <!-- 中：播放控制 -->
      <div class="mp-center">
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
        <button class="mp-ctrl-btn previous" :title="t('tray.previous')" :aria-label="t('tray.previous')" @click="player.previous()">
          <span class="material-symbols-rounded filled">skip_previous</span>
        </button>
        <button
          class="mp-play-btn"
          :class="{ loading: player.isLoadingAudioSlow }"
          :title="player.isPlaying ? t('tray.pause') : t('tray.play')"
          :aria-label="player.isPlaying ? t('tray.pause') : t('tray.play')"
          :disabled="player.isLoadingAudio"
          @click="player.togglePlayPause()"
        >
          <PlayPauseGlyph :playing="player.isPlaying" />
          <svg class="mp-play-ring" viewBox="0 0 48 48" aria-hidden="true"><circle cx="24" cy="24" r="22.5" pathLength="100" /></svg>
        </button>
        <button class="mp-ctrl-btn next" :title="t('tray.next')" :aria-label="t('tray.next')" @click="player.next()">
          <span class="material-symbols-rounded filled">skip_next</span>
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

      <!-- 右：时间、音量与工具 -->
      <div class="mp-right">
        <span class="mp-time">{{ player.durationMs > 0 ? `${currentTimeFormatted} / ${durationFormatted}` : '' }}</span>
        <div class="mp-volume" @wheel.prevent="onVolumeWheel">
          <span class="mp-volume-drawer">
            <EditableRangeValue
              :model-value="player.volume"
              class="mp-volume-label"
              :min="0"
              :max="1"
              :step="0.01"
              :input-scale="100"
              :input-width="40"
              :display-value="String(volumePercent)"
              :aria-label="t('player.volume')"
              @update:model-value="player.setVolume($event)"
            />
            <input
              type="range"
              min="0"
              max="1"
              step="0.01"
              :value="player.volume"
              class="mp-volume-slider"
              :aria-label="t('player.volume')"
              :style="{ '--volume': `${volumePercent}%` }"
              @pointerdown="blurAfterDrag"
              @input="player.setVolume(parseFloat(($event.target as HTMLInputElement).value))"
            />
          </span>
          <!-- 移上来就会抽出音量条，不设 title，免得提示盖住它 -->
          <button class="mp-tool-btn" :aria-label="t('shortcuts.mute')" @click="toggleMute">
            <span class="material-symbols-rounded">{{ volumeIcon }}</span>
          </button>
        </div>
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
        <button class="mp-tool-btn" :title="t('player.queue')" :aria-label="t('player.queue')" @click="emit('toggleQueue')">
          <span class="material-symbols-rounded">queue_music</span>
        </button>
        <button class="mp-tool-btn mp-tool-expand" :title="t('tray.open_now_playing')" :aria-label="t('tray.open_now_playing')" @click="emit('expand')">
          <span class="material-symbols-rounded">keyboard_arrow_up</span>
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped lang="scss">
.mini-player {
  position: fixed;
  bottom: 0;
  left: var(--sidebar-width, 228px);
  right: 0;
  z-index: 100;
  height: var(--mini-player-height, 76px);
  background: var(--md-surface-container-lowest);
  box-shadow: 0 -1px 0 var(--hairline);
  container-type: inline-size;
  transition: left 260ms var(--ease-emphasized);
}

/* ---------- 进度 ---------- */
.progress-track {
  position: absolute;
  inset: -7px 0 auto;
  z-index: 2;
  height: 16px;
  cursor: pointer;
  touch-action: none;
}

/* 线从 3px 长到 6px 用 scaleY，上沿不动，往下长进播放条里 */
.progress-rail {
  position: absolute;
  inset: 6px 0 auto;
  height: 6px;
  overflow: hidden;
  background: color-mix(in srgb, var(--md-on-surface) 9%, transparent);
  transform: scaleY(0.5);
  transform-origin: top;
  transition: transform 220ms var(--spring-soft);

  .hovering &, .dragging & { transform: none; }
}

.progress-fill {
  position: absolute;
  inset: 0;
  background: var(--md-primary);
  transform: scaleX(0);
  transform-origin: left center;
}

.progress-thumb-track { position: absolute; inset: 0; pointer-events: none; }

.progress-thumb {
  position: absolute;
  top: 9px;
  left: 0;
  width: 14px;
  height: 14px;
  border-radius: 50%;
  background: var(--md-primary);
  box-shadow: 0 0 0 3px var(--md-surface-container-lowest), 0 2px 8px rgb(0 0 0 / 0.24);
  transform: translate(-50%, -50%) scale(0);
  transition: transform 260ms var(--spring-pop);

  .hovering & { transform: translate(-50%, -50%); }
  .dragging & { transform: translate(-50%, -50%) scale(1.15); }
}

.settling .progress-fill,
.settling .progress-thumb-track { transition: transform 420ms var(--spring-soft); }

.progress-tooltip {
  position: absolute;
  bottom: calc(100% + 2px);
  padding: 4px 9px;
  border-radius: 8px;
  background: var(--md-inverse-surface);
  color: var(--md-inverse-on-surface);
  font-size: var(--fs-11);
  font-weight: 550;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  pointer-events: none;
  box-shadow: var(--shadow-2);
  transform: translateX(-50%);
  transform-origin: 50% 100%;
}
.progress-tooltip-enter-active { transition: opacity 120ms ease-out, transform 240ms var(--spring-pop); }
.progress-tooltip-leave-active { transition: opacity 100ms ease-in; }
.progress-tooltip-enter-from { opacity: 0; transform: translateX(-50%) translateY(6px) scale(0.9); }
.progress-tooltip-leave-to { opacity: 0; }

/* ---------- 三栏：两侧等宽，播放键始终在正中 ---------- */
.mp-body {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
  align-items: center;
  gap: 20px;
  height: 100%;
  padding: 3px 16px 0;
}

.mp-left { display: flex; align-items: center; gap: 4px; min-width: 0; }

.mp-now {
  display: flex;
  align-items: center;
  gap: 14px;
  min-width: 0;
  max-width: 100%;
  padding: 0 6px 0 0;
  border-radius: 14px;
  text-align: left;

  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 3px; }
}

.mp-cover {
  position: relative;
  display: grid;
  place-items: center;
  /* 要写 width：只写 flex-basis 时，WebKit 算按钮的内容宽度不会按 50px 算封面，歌名因此被截短 */
  flex: none;
  width: 50px;
  height: 50px;
  overflow: hidden;
  border-radius: 13px;
  background: var(--md-surface-container-highest);
  box-shadow: 0 3px 10px rgb(0 0 0 / 0.14);
  transition: transform 320ms var(--spring-pop), box-shadow 220ms ease-out;

  .mp-now:hover & { transform: scale(1.05); box-shadow: 0 6px 18px rgb(0 0 0 / 0.2); }
  .mp-now:active & { transform: scale(0.97); }
}

.mp-cover-empty { font-size: 20px; color: var(--md-on-surface-variant); opacity: 0.6; }

.mp-cover-img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }

.mp-cover-expand {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  background: rgb(0 0 0 / 0.36);
  color: #fff;
  opacity: 0;
  transition: opacity 160ms ease-out;

  .material-symbols-rounded { font-size: 28px; transform: translateY(8px); transition: transform 280ms var(--spring-pop); }
  .mp-now:hover &, .mp-now:focus-visible & { opacity: 1; .material-symbols-rounded { transform: none; } }
}

/* 新旧两首叠在同一格里交错，行高不变，切歌时不上下跳 */
.mp-info { display: grid; min-width: 0; }
.mp-meta { grid-area: 1 / 1; display: flex; flex-direction: column; justify-content: center; gap: 1px; min-width: 0; min-height: 44px; }

.mp-title,
.mp-artist { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

.mp-title { font-size: calc(14.5px * var(--text-scale)); font-weight: 650; letter-spacing: var(--tracking-title); line-height: 1.45; }
.mp-artist { font-size: var(--fs-12); line-height: 1.45; color: var(--md-on-surface-variant); }

.mp-like {
  opacity: 0.75;
  .material-symbols-rounded { transition: transform 420ms var(--spring-pop); }
  &.liked { opacity: 1; color: var(--md-error); .material-symbols-rounded { animation: mp-like 460ms var(--spring-pop); } }
}
@keyframes mp-like { from { transform: scale(0.4); } to { transform: none; } }

/* ---------- 播放控制 ---------- */
.mp-center { display: flex; align-items: center; gap: 6px; }

.mp-ctrl-btn,
.mp-tool-btn {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 38px;
  height: 38px;
  border-radius: 50%;
  color: var(--md-on-surface-variant);
  transition: color 150ms ease-out, background 150ms ease-out, transform 260ms var(--spring-pop);

  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  &:active { transform: scale(0.88); transition-duration: 150ms, 150ms, 90ms; }
  &.active { color: var(--md-primary); }
}

.mp-ctrl-btn {
  color: var(--md-on-surface);
  .material-symbols-rounded { font-size: 27px; transition: transform 300ms var(--spring-pop); }
  &.small { width: 34px; height: 34px; color: var(--md-on-surface-variant); .material-symbols-rounded { font-size: 20px; } }
  &.small.active { color: var(--md-primary); }
  /* 按下时往切歌的方向顶一下 */
  &.next:active .material-symbols-rounded { transform: translateX(3px); }
  &.previous:active .material-symbols-rounded { transform: translateX(-3px); }
}

.mp-tool-btn {
  width: 36px;
  height: 36px;
  .material-symbols-rounded { font-size: 20px; transition: transform 300ms var(--spring-pop); }
}

.mp-tool-expand:hover .material-symbols-rounded { transform: translateY(-2px); }

.mp-play-btn {
  position: relative;
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 46px;
  height: 46px;
  margin: 0 6px;
  border-radius: 50%;
  background: var(--md-primary);
  color: var(--md-on-primary);
  font-size: 25px;
  box-shadow: 0 4px 14px color-mix(in srgb, var(--md-primary) 32%, transparent);
  transition: transform 300ms var(--spring-pop), box-shadow 220ms ease-out;

  &:hover:not(:disabled) { transform: scale(1.07); box-shadow: 0 6px 20px color-mix(in srgb, var(--md-primary) 44%, transparent); }
  &:active:not(:disabled) { transform: scale(0.92); transition-duration: 90ms, 90ms; }
  &:disabled { cursor: default; }
  &:focus-visible { outline-offset: 5px; }
}

/* 加载时按钮不变淡，外面转一圈细环 */
.mp-play-ring {
  position: absolute;
  inset: -5px;
  fill: none;
  stroke: var(--md-primary);
  stroke-width: 2.5;
  stroke-linecap: round;
  opacity: 0;
  transition: opacity 200ms ease-out;
  pointer-events: none;

  circle { stroke-dasharray: 26 74; }
  .loading & { opacity: 1; animation: mp-ring 900ms linear infinite; }
}
@keyframes mp-ring { to { transform: rotate(360deg); } }

/* ---------- 右侧 ---------- */
.mp-right { display: flex; align-items: center; justify-content: flex-end; gap: 2px; min-width: 0; }

.mp-time {
  margin-right: 8px;
  overflow: hidden;
  font-size: var(--fs-12);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  color: var(--md-on-surface-variant);
  transition: opacity 140ms ease-out;
  /* 音量条往左抽出时盖过这里，先让开。条件必须和下面音量条展开的一致：
     换成 :focus-within 的话，鼠标拖过滑块后焦点还在滑块上，指针移开后时间就再也不出来 */
  .mp-right:has(.mp-volume:hover, .mp-volume :focus-visible, .mp-volume :active) & { opacity: 0; }
  @supports not selector(:has(a)) {
    .mp-right:hover & { opacity: 0; }
  }
}

/* 音量条平时收在图标里，指针移上来往左抽出，右边的按钮不会被挤动。
   抽屉的宽度就是里面几段之和：左边留白、数字、间隔、滑轨，滑到头时圆点也完整露出来 */
.mp-volume {
  --volume-inset: 16px;
  --volume-label: 28px;
  --volume-gap: 12px;
  --volume-track: 96px;
  display: flex;
  align-items: center;
  border-radius: 18px;
  transition: background 180ms ease-out;

  /* 点数字直接输入时，输入框和确认键要占更宽 */
  &:has(.editing) { --volume-label: 68px; --volume-track: 72px; }
}

.mp-volume-drawer {
  display: flex;
  align-items: center;
  /* 内容靠右贴着图标，抽出时从右往左露出来，不跟着变形 */
  justify-content: flex-end;
  width: 0;
  overflow: hidden;
  opacity: 0;
  transition: width 320ms var(--spring-soft), opacity 160ms ease-out;
}

.mp-volume:hover, .mp-volume:has(:focus-visible), .mp-volume:has(:active) {
  background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
  .mp-volume-drawer {
    width: calc(var(--volume-inset) + var(--volume-label) + var(--volume-gap) + var(--volume-track) + 6px);
    opacity: 1;
  }
  .mp-tool-btn { background: transparent; color: var(--md-on-surface); }
}

.mp-volume-label {
  flex: 0 0 var(--volume-label);
  margin-right: var(--volume-gap);
  font-size: var(--fs-12);
  font-weight: 550;
  font-variant-numeric: tabular-nums;
  text-align: right;
  color: var(--md-on-surface-variant);
}

.mp-volume-slider {
  flex: 0 0 var(--volume-track);
  width: var(--volume-track);
  height: 24px;
  margin: 0 6px 0 0;
  appearance: none;
  background: transparent;
  outline: none;
  cursor: pointer;

  &::-webkit-slider-runnable-track {
    height: 4px;
    border-radius: 2px;
    background: linear-gradient(to right, var(--md-primary) var(--volume, 0%), color-mix(in srgb, var(--md-on-surface) 14%, transparent) var(--volume, 0%));
  }

  &::-webkit-slider-thumb {
    appearance: none;
    width: 12px;
    height: 12px;
    margin-top: -4px;
    border-radius: 50%;
    background: var(--md-primary);
    transition: transform 220ms var(--spring-pop);
  }
  &:hover::-webkit-slider-thumb { transform: scale(1.15); }
  &:active::-webkit-slider-thumb { transform: scale(1.35); }
}

/* 窄窗口：先收起次要按钮，保证歌曲信息与主控件不被挤压；音量条也缩短，不碰到播放控制 */
@container (max-width: 980px) {
  .mp-volume { --volume-inset: 14px; --volume-label: 0px; --volume-gap: 0px; --volume-track: 62px; }
  .mp-volume-label { display: none; }
}
@container (max-width: 860px) {
  .mp-time, .mp-tool-expand { display: none; }
}
@container (max-width: 800px) {
  .mp-tool-lyrics, .mp-tool-together { display: none; }
}
@container (max-width: 680px) {
  .mp-ctrl-btn.small, .mp-like { display: none; }
  .mp-body { gap: 10px; padding: 3px 12px 0; }
}

/* ---------- 切歌 ---------- */
.mp-meta-next-enter-active, .mp-meta-prev-enter-active { transition: opacity 240ms ease-out 90ms, transform 420ms var(--spring-soft) 70ms; }
.mp-meta-next-leave-active, .mp-meta-prev-leave-active { transition: opacity 90ms ease-in, transform 140ms ease-in; }
.mp-meta-next-enter-from, .mp-meta-prev-leave-to { opacity: 0; transform: translateX(18px); }
.mp-meta-next-leave-to, .mp-meta-prev-enter-from { opacity: 0; transform: translateX(-18px); }

.mp-cover-next-enter-active, .mp-cover-prev-enter-active,
.mp-cover-next-leave-active, .mp-cover-prev-leave-active { transition: transform 420ms var(--spring-soft); }
.mp-cover-next-enter-from, .mp-cover-prev-leave-to { transform: translateX(100%); }
.mp-cover-next-leave-to, .mp-cover-prev-enter-from { transform: translateX(-100%); }
</style>
