<script setup lang="ts">
// 换歌时按模组写的样子移动封面。停着的时候只画两边露出来的，中间那张仍是播放页自己的
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { CoverMotion } from '@/modules/mods/look/coverMotion'
import { CoverDeck, type DeckCard, type DeckTurn } from '@/modules/mods/look/deck'
import { usePlayerStore } from '@/stores/player'
import { coverImageUrl } from '@/utils/bilibiliCover'
import { cancelFrame, scheduleFrame } from '@/utils/frameLoop'
import { getTrackCoverUrl } from '@/utils/trackCover'

const props = defineProps<{ motion: CoverMotion, songKey: string, coverUrl: string, turn: DeckTurn }>()
const emit = defineEmits<{ moving: [isMoving: boolean] }>()

const LONGEST_STEP = 0.1
const player = usePlayerStore()
const root = ref<HTMLElement>()
const deck = new CoverDeck()
const isMoving = ref(false)
const frame = ref(0)
/** 封面两边各有多少地方。移出去的封面到这里为止，不会盖住歌词 */
const room = ref(0)
let size = 0
let handle = 0
let previousMs = 0

/** 往 `step` 那边切歌会切到的那首的封面，随机播放时按打乱以后的顺序 */
function coverBeside(step: 1 | -1): string {
  const { queueDisplayIndices: order, queueDisplayCurrentIndex: current, repeatMode, queue } = player
  if (current < 0) return ''
  const skips = player.queueSkips()
  for (let away = 1; away <= order.length; away++) {
    const place = current + step * away
    const index = order[repeatMode === 'all' ? (place + order.length) % order.length : place]
    if (index === undefined) return ''
    if (!skips(index)) return coverImageUrl(getTrackCoverUrl(queue[index], 'detail'))
  }
  return ''
}
const beside = computed(() => (
  props.motion.showsSides ? { previous: coverBeside(-1), next: coverBeside(1) } : { previous: '', next: '' }
))

/** 用键盘、托盘切歌时没有方向，看它在队列里往哪边挪了 */
let place = player.queueDisplayCurrentIndex
function turnOf(): DeckTurn {
  const before = place
  place = player.queueDisplayCurrentIndex
  if (props.turn !== 'neutral') return props.turn
  return place === before - 1 ? 'prev' : 'next'
}

interface ShownCard extends DeckCard { style: Record<string, string> }
const cards = computed<ShownCard[]>(() => {
  // 位置在弹簧里，不是响应式的，走一帧重算一次
  void frame.value
  void props.songKey
  void props.coverUrl
  return deck.shown(beside.value)
    .filter(card => isMoving.value || !deck.isCurrent(card))
    .map(card => ({ ...card, style: deck.style(card, props.motion, size) }))
})

function setMoving(value: boolean): void {
  if (isMoving.value === value) return
  isMoving.value = value
  emit('moving', value)
}

function tick(nowMs: number): void {
  const seconds = previousMs ? Math.min((nowMs - previousMs) / 1000, LONGEST_STEP) : 0
  previousMs = nowMs
  deck.advance(seconds, props.motion)
  frame.value++
  handle = deck.isMoving ? scheduleFrame(tick) : 0
  if (!handle) setMoving(false)
}

function measure(): void {
  const element = root.value
  if (!element) return
  size = element.clientWidth
  const stage = element.closest('.np-left')?.getBoundingClientRect()
  room.value = stage ? Math.max(0, Math.floor(element.getBoundingClientRect().left - stage.left)) : 0
}

watch(() => [props.songKey, props.coverUrl], () => {
  measure()
  const isAnimated = !!size && !document.hidden && !window.matchMedia('(prefers-reduced-motion: reduce)').matches
  deck.place({ key: props.songKey, url: props.coverUrl }, turnOf(), isAnimated)
  if (!deck.isMoving || handle) return
  previousMs = 0
  setMoving(true)
  handle = scheduleFrame(tick)
}, { immediate: true })

function follow(): void {
  measure()
  frame.value++
}
onMounted(() => {
  follow()
  window.addEventListener('resize', follow, { passive: true })
})
onBeforeUnmount(() => {
  window.removeEventListener('resize', follow)
  cancelFrame(handle)
  setMoving(false)
})
</script>

<template>
  <div ref="root" class="cover-deck" :style="{ clipPath: `inset(-100vh ${-room}px)` }" aria-hidden="true">
    <img
      v-for="card in cards"
      :key="card.index"
      :src="card.url"
      :style="card.style"
      class="cover-deck-card"
      referrerpolicy="no-referrer"
      alt=""
    />
  </div>
</template>

<style scoped>
.cover-deck {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  height: 100%;
  z-index: 0;
  pointer-events: none;
}

.cover-deck-card {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  height: 100%;
  object-fit: cover;
  border-radius: 24px;
  box-shadow: 0 16px 48px rgba(0, 0, 0, 0.5);
  will-change: transform, opacity;
}
</style>
