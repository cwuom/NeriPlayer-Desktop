<script setup lang="ts">
// 每日推荐：底色取自今天第一首的封面，右边一叠封面，指针移上来会摊开，点哪张从哪首开始
import { computed, onBeforeUnmount, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import PlayPauseGlyph from '@/components/player/PlayPauseGlyph.vue'
import type { HomeSectionState } from '@/modules/library/neteaseHome'
import { homeSectionFailureText } from '@/modules/search/neteaseFailure'
import { usePlayerStore, type TrackInfo } from '@/stores/player'

const props = defineProps<{ title: string; note: string; section: HomeSectionState }>()
const emit = defineEmits<{
  more: []
  retry: []
  play: [songs: TrackInfo[], index: number]
  songMenu: [event: MouseEvent, songs: TrackInfo[], index: number]
}>()

const FAN = 3
const { t } = useI18n()
const player = usePlayerStore()

const songs = computed(() => props.section.songs)
const fan = computed(() => songs.value.slice(0, FAN))
const highlights = computed(() => fan.value.map(song => song.title).join(' · '))
/** 刷新失败时之前的歌还在，照样能放，但要说明没刷新成功 */
const errorText = computed(() => {
  if (!props.section.error || props.section.loading) return ''
  const failure = homeSectionFailureText(props.section.error)
  return t(failure.key, failure.params ?? {})
})
/** 正在放的就是今天这份歌单里的歌：按钮变成暂停，不从头再来 */
const current = computed(() => songs.value.some(song => song.id === player.currentTrack?.id))
const playing = computed(() => current.value && player.isPlaying)

function toggle() {
  if (current.value) void player.togglePlayPause()
  else if (songs.value.length) emit('play', songs.value, 0)
}

// 封面跟着指针轻轻偏一点，前后几张偏的幅度不同，叠出远近。
// 每帧向目标靠近一截；用 transition 的话指针每动一下都会从头起步再回弹，封面一直抖
const FOLLOW = 0.16
const cardRef = ref<HTMLElement | null>(null)
const lean = { x: 0, y: 0, targetX: 0, targetY: 0, frame: 0 }

function follow() {
  lean.x += (lean.targetX - lean.x) * FOLLOW
  lean.y += (lean.targetY - lean.y) * FOLLOW
  const arrived = Math.abs(lean.targetX - lean.x) + Math.abs(lean.targetY - lean.y) < 0.004
  if (arrived) Object.assign(lean, { x: lean.targetX, y: lean.targetY })
  cardRef.value?.style.setProperty('--lean-x', lean.x.toFixed(4))
  cardRef.value?.style.setProperty('--lean-y', lean.y.toFixed(4))
  lean.frame = arrived ? 0 : requestAnimationFrame(follow)
}
function leanTo(x: number, y: number) {
  Object.assign(lean, { targetX: x, targetY: y })
  if (!lean.frame) lean.frame = requestAnimationFrame(follow)
}
function onPointerMove(event: PointerEvent) {
  if (event.pointerType === 'touch' || !cardRef.value || window.matchMedia('(prefers-reduced-motion: reduce)').matches) return
  const rect = cardRef.value.getBoundingClientRect()
  leanTo((event.clientX - rect.left) / rect.width - 0.5, (event.clientY - rect.top) / rect.height - 0.5)
}
onBeforeUnmount(() => cancelAnimationFrame(lean.frame))
</script>

<template>
  <section ref="cardRef" class="feature-card daily-card" :aria-label="title" @pointermove="onPointerMove" @pointerleave="leanTo(0, 0)">
    <Transition name="daily-backdrop">
      <span v-if="fan[0]?.coverUrl" :key="fan[0].coverUrl" class="daily-backdrop" aria-hidden="true">
        <BilibiliCoverImage :src="fan[0].coverUrl" :thumbnail="[120, 120]" />
      </span>
    </Transition>

    <div class="daily-copy">
      <h2 class="feature-title" :class="{ long: title.length > 7 }">{{ title }}</h2>
      <p class="feature-note">{{ note }}</p>
      <p v-if="errorText" class="daily-highlights" role="status">{{ errorText }}</p>
      <p v-else class="daily-highlights">{{ highlights || (section.loading ? t('player.loading') : t('home.no_recommendations')) }}</p>
      <div class="daily-actions">
        <button
          v-if="songs.length || !errorText"
          type="button"
          class="feature-play"
          :disabled="!songs.length"
          :title="playing ? t('tray.pause') : t('player.play_all')"
          :aria-label="playing ? t('tray.pause') : t('player.play_all')"
          @click="toggle"
        ><PlayPauseGlyph :playing="playing" /></button>
        <button v-if="errorText" type="button" class="daily-more" @click="emit('retry')">{{ t('player.retry') }}</button>
        <button v-else type="button" class="daily-more" @click="emit('more')">
          {{ t('home.more') }}<span class="material-symbols-rounded" aria-hidden="true">chevron_right</span>
        </button>
      </div>
    </div>

    <div class="daily-fan">
      <button
        v-for="(song, index) in fan"
        :key="song.id"
        type="button"
        class="fan-cover"
        :style="{ '--n': index }"
        :title="`${song.title} · ${song.artist}`"
        :aria-label="`${t('player.play_track')} ${song.title}`"
        @click="emit('play', songs, index)"
        @contextmenu="emit('songMenu', $event, songs, index)"
      >
        <span class="fan-face">
          <span class="material-symbols-rounded" aria-hidden="true">music_note</span>
          <BilibiliCoverImage v-if="song.coverUrl" :src="song.coverUrl" />
        </span>
      </button>
    </div>
  </section>
</template>

<style scoped lang="scss">
@use './homeSection.scss' as section;

.feature-card { @include section.feature; }
.feature-title {
  @include section.feature-title;
  /* 译名较长的语言缩一号，在封面旁边也能写全 */
  &.long { font-size: calc(21px * var(--text-scale)); }
}
.feature-note { @include section.feature-note; }
.feature-play { @include section.feature-play; }

.daily-card {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 240px;
  gap: 12px;
  background: oklch(0.42 0.06 280);
}

.daily-backdrop {
  position: absolute;
  inset: 0;

  :deep(img) {
    position: absolute;
    inset: -30%;
    width: 160%;
    height: 160%;
    object-fit: cover;
    filter: blur(56px) saturate(1.3);
  }
  /* 封面多亮都压得住白字 */
  &::after {
    content: '';
    position: absolute;
    inset: 0;
    background: linear-gradient(100deg, rgb(12 10 20 / 0.58), rgb(12 10 20 / 0.24));
  }
}
.daily-backdrop-enter-active, .daily-backdrop-leave-active { transition: opacity 500ms ease; }
.daily-backdrop-enter-from, .daily-backdrop-leave-to { opacity: 0; }

.daily-copy { position: relative; display: flex; flex-direction: column; min-width: 0; }

.daily-highlights {
  display: -webkit-box;
  margin-top: 12px;
  overflow: hidden;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  font-size: var(--fs-13);
  line-height: 1.55;
  /* 歌名整首换行，不从中间断开 */
  word-break: keep-all;
  overflow-wrap: anywhere;
  color: rgb(255 255 255 / 0.84);
}

.daily-actions { display: flex; align-items: center; gap: 10px; margin-top: auto; }

.daily-more {
  display: inline-flex;
  align-items: center;
  height: 34px;
  padding: 0 8px 0 14px;
  border-radius: 17px;
  font-size: var(--fs-13);
  font-weight: 600;
  color: #fff;
  transition: background 160ms ease-out, transform 260ms var(--spring-pop);

  .material-symbols-rounded { font-size: 18px; transition: transform 300ms var(--spring-pop); }
  &:hover { background: rgb(255 255 255 / 0.18); .material-symbols-rounded { transform: translateX(3px); } }
  &:active { transform: scale(0.95); }
  &:focus-visible { outline-color: #fff; }
}

/* ---------- 一叠封面 ---------- */
.daily-fan { position: relative; align-self: center; height: 148px; }

.fan-cover {
  position: absolute;
  top: 8px;
  left: 10px;
  z-index: calc(3 - var(--n));
  width: 132px;
  height: 132px;
  border-radius: 16px;
  /* --s 是摊开的程度：平时 0，指针进来 1 */
  --s: 0;
  transform:
    translate(calc(var(--n) * (40px + var(--s) * 12px)), calc(var(--n) * -1px))
    rotate(calc(-5deg + var(--n) * (6deg + var(--s) * 2deg) - var(--s) * 2deg))
    scale(calc(1 - var(--n) * (0.08 - var(--s) * 0.03)));
  transition: transform 460ms var(--spring-pop);

  .daily-card:hover &, .daily-fan:focus-within & { --s: 1; }
  &:hover .fan-face { box-shadow: 0 16px 40px rgb(0 0 0 / 0.42); translate: 0 -6px; }
  &:active .fan-face { scale: 0.96; }
  &:focus-visible { outline-color: #fff; }
}

/* 抬起和跟随指针只动这一层，它不接收指针；按钮留在原地，封面不会从指针底下跑开又弹回来 */
.fan-face {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  overflow: hidden;
  border-radius: inherit;
  background: oklch(0.5 0.04 280);
  box-shadow: 0 10px 28px rgb(0 0 0 / 0.32);
  color: rgb(255 255 255 / 0.5);
  pointer-events: none;
  transform: translate(calc(var(--lean-x, 0) * (14px - var(--n) * 4px)), calc(var(--lean-y, 0) * (10px - var(--n) * 3px)));
  transition: translate 320ms var(--spring-pop), scale 220ms var(--spring-pop), box-shadow 240ms ease-out;

  :deep(img) { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
}

@container (max-width: 460px) {
  .daily-card { grid-template-columns: minmax(0, 1fr) 160px; }
  .fan-cover { width: 104px; height: 104px; top: 20px; }
}
</style>
