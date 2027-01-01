<script setup lang="ts">
// 私人漫游：选一个台就一直放下去。每个台有自己的颜色，换台时颜色从点的地方漫开
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import PlayPauseGlyph from '@/components/player/PlayPauseGlyph.vue'
import GlidePill from '@/components/ui/GlidePill.vue'
import { useScrollRow } from '@/composables/useScrollRow'
import { moveRovingFocus, syncRovingTabStop } from '@/modules/layout/rovingFocus'
import { roamingAura, type RoamingAura } from '@/modules/netease/roamingAura'
import {
  ROAMING_GROUPS, roamingModeTitleKey, roamingModesOf, type RoamingGroup, type RoamingMode,
} from '@/modules/netease/roamingModes'
import { usePlayerStore } from '@/stores/player'
import { useRoamingStore } from '@/stores/roaming'

interface AuraLayer { key: number; aura: RoamingAura; origin: string }

/** 台多的类别分两行，横向滑动看剩下的 */
const TWO_ROWS_FROM = 6

const roaming = useRoamingStore()
const player = usePlayerStore()
const { t, te } = useI18n()

const group = ref<RoamingGroup>(roaming.activeMode?.group ?? 'mood')
const stations = computed(() => roamingModesOf(group.value))
const rowRef = ref<HTMLElement | null>(null)
const { canPrev, canNext, updateEdges, page } = useScrollRow(rowRef)

const playing = computed(() => Boolean(roaming.activeMode) && player.isPlaying)
const status = computed(() => roaming.activeMode
  ? t(roaming.starting ? 'roaming.starting' : 'roaming.active', { mode: roaming.activeTitle })
  : t('roaming.idle'))
const describe = (mode: RoamingMode) => te(`roaming.descriptions.${mode.id}`) ? t(`roaming.descriptions.${mode.id}`) : undefined

// 新颜色盖在旧颜色上面漫开，铺满后只留最上面一层
let layerKey = 0
let origin = '20% 60%'
const layers = ref<AuraLayer[]>([{ key: layerKey, aura: roamingAura(roaming.activeMode), origin }])
watch(() => roaming.activeMode, (mode) => {
  layers.value.push({ key: ++layerKey, aura: roamingAura(mode), origin })
  origin = '20% 60%'
  if (mode) group.value = mode.group
})
/** 连着换台时中间那层会先铺满，这时撤掉下面的层会打断最上面那层，所以只等最上面的铺满 */
function settleLayers(key: number) {
  const top = layers.value[layers.value.length - 1]
  if (top.key === key) layers.value = [top]
}

const cardRef = ref<HTMLElement | null>(null)
function start(mode: RoamingMode, event?: MouseEvent) {
  const rect = cardRef.value?.getBoundingClientRect()
  // 键盘触发的点击没有坐标，从左边漫开
  if (rect && event?.detail) origin = `${event.clientX - rect.left}px ${event.clientY - rect.top}px`
  roaming.start(mode)
}

/** 没开时从当前类别的第一个台开始；开着时就是播放 / 暂停 */
function toggle(event: MouseEvent) {
  if (roaming.activeMode) void player.togglePlayPause()
  else start(stations.value[0], event)
}

watch(() => [group.value, roaming.activeMode?.id], () => void nextTick(centerActive))
onMounted(centerActive)

function centerActive() {
  const row = rowRef.value
  const station = row?.querySelector<HTMLElement>('[aria-checked="true"]')
  // 只滚这一行，不用 scrollIntoView：卡片在屏幕外时它会带着整个首页一起滚
  if (row) row.scrollTo({ left: station ? station.offsetLeft - (row.clientWidth - station.offsetWidth) / 2 : 0, behavior: 'smooth' })
}
</script>

<template>
  <section ref="cardRef" class="feature-card roaming-card" :class="{ playing }" :aria-label="t('roaming.title')">
    <div
      v-for="(layer, index) in layers"
      :key="layer.key"
      class="aura"
      :class="{ flood: index > 0 }"
      :style="{ '--hue-a': layer.aura[0], '--hue-b': layer.aura[1], '--origin': layer.origin }"
      aria-hidden="true"
      @animationend.self="settleLayers(layer.key)"
    ><i /><i /></div>

    <header class="roaming-head">
      <div class="roaming-copy">
        <h2 class="feature-title">{{ t('roaming.title') }}</h2>
        <Transition name="roaming-status" mode="out-in">
          <p :key="status" class="feature-note" role="status">{{ status }}</p>
        </Transition>
      </div>
      <Transition name="roaming-stop">
        <button v-if="roaming.activeMode" type="button" class="roaming-stop" :title="t('roaming.stop')" :aria-label="t('roaming.stop')" @click="roaming.stop()">
          <span class="material-symbols-rounded">close</span>
        </button>
      </Transition>
      <button
        type="button"
        class="feature-play"
        :disabled="roaming.starting"
        :title="t(roaming.activeMode ? (playing ? 'tray.pause' : 'tray.play') : 'roaming.start')"
        :aria-label="t(roaming.activeMode ? (playing ? 'tray.pause' : 'tray.play') : 'roaming.start')"
        @click="toggle"
      ><PlayPauseGlyph :playing="playing" /></button>
    </header>

    <div class="roaming-groups" role="group" :aria-label="t('roaming.bands')">
      <GlidePill :follow="group" />
      <button
        v-for="item in ROAMING_GROUPS"
        :key="item"
        type="button"
        class="roaming-group"
        :data-glide-active="group === item ? '' : undefined"
        :class="{ selected: group === item, playing: roaming.activeMode?.group === item }"
        :aria-pressed="group === item"
        @click="group = item"
      >{{ t(`roaming.groups.${item}`) }}</button>
    </div>

    <div class="roaming-window">
      <div ref="rowRef" class="roaming-row" :class="{ 'fade-start': canPrev, 'fade-end': canNext }" @scroll.passive="updateEdges">
        <Transition name="roaming-swap" mode="out-in" @enter="centerActive">
          <div
            :key="group"
            class="roaming-stations"
            :class="{ single: stations.length < TWO_ROWS_FROM }"
            role="radiogroup"
            :aria-label="t(`roaming.groups.${group}`)"
            @focusin="syncRovingTabStop"
            @keydown="moveRovingFocus($event, { axis: 'horizontal' })"
          >
            <button
              v-for="(mode, index) in stations"
              :key="mode.id"
              type="button"
              class="roaming-station"
              data-rove
              role="radio"
              :style="{ '--i': index }"
              :tabindex="mode.id === roaming.activeMode?.id || (index === 0 && roaming.activeMode?.group !== group) ? 0 : -1"
              :aria-checked="mode.id === roaming.activeMode?.id"
              :title="describe(mode)"
              @click="start(mode, $event)"
            >{{ t(roamingModeTitleKey(mode)) }}</button>
          </div>
        </Transition>
      </div>
      <button type="button" class="roaming-page prev" :class="{ shown: canPrev }" :inert="!canPrev" :aria-label="t('home.previous_page')" @click="page(-1)">
        <span class="material-symbols-rounded" aria-hidden="true">chevron_left</span>
      </button>
      <button type="button" class="roaming-page next" :class="{ shown: canNext }" :inert="!canNext" :aria-label="t('home.next_page')" @click="page(1)">
        <span class="material-symbols-rounded" aria-hidden="true">chevron_right</span>
      </button>
    </div>
  </section>
</template>

<style scoped lang="scss">
@use './homeSection.scss' as section;
@use '@/styles/restingRow' as row;

.feature-card { @include section.feature; }
.feature-title { @include section.feature-title; }
.feature-note { @include section.feature-note; }
.feature-play { @include section.feature-play; }

.roaming-card { display: flex; flex-direction: column; }

/* ---------- 光 ---------- */
.aura {
  position: absolute;
  inset: 0;
  overflow: hidden;
  background: linear-gradient(115deg, oklch(0.55 0.15 var(--hue-a)), oklch(0.44 0.13 var(--hue-b)));

  i {
    position: absolute;
    width: 62%;
    aspect-ratio: 1;
    border-radius: 50%;
    animation: aura-drift 14s ease-in-out infinite alternate;
    /* 没在播时停住，不白耗电 */
    animation-play-state: paused;
  }
  i:first-child {
    top: -55%;
    left: -12%;
    background: radial-gradient(closest-side, oklch(0.74 0.16 var(--hue-a) / 0.85), transparent);
  }
  i:last-child {
    right: -10%;
    bottom: -75%;
    background: radial-gradient(closest-side, oklch(0.7 0.17 var(--hue-b) / 0.8), transparent);
    animation-duration: 19s;
    animation-direction: alternate-reverse;
  }
}
.playing .aura i { animation-play-state: running; }
@keyframes aura-drift {
  from { transform: translate(-8%, -4%) scale(0.95); }
  50% { transform: translate(26%, 14%) scale(1.15); }
  to { transform: translate(54%, -6%) scale(1); }
}

.aura.flood { animation: aura-flood 900ms cubic-bezier(0.3, 0.1, 0.2, 1) both; }
@keyframes aura-flood {
  from { clip-path: circle(0 at var(--origin)); }
  to { clip-path: circle(150% at var(--origin)); }
}

/* ---------- 标题 ---------- */
.roaming-head { display: flex; align-items: flex-start; gap: 10px; }
.roaming-copy { flex: 1; min-width: 0; }

.roaming-stop {
  display: grid;
  place-items: center;
  width: 34px;
  height: 34px;
  margin-top: 5px;
  border-radius: 50%;
  color: rgb(255 255 255 / 0.85);
  transition: background 150ms ease-out, transform 260ms var(--spring-pop);

  .material-symbols-rounded { font-size: 20px; }
  &:hover { background: rgb(255 255 255 / 0.18); }
  &:active { transform: scale(0.88); }
  &:focus-visible { outline-color: #fff; }
}
.roaming-stop-enter-active { transition: opacity 180ms ease-out, transform 320ms var(--spring-pop); }
.roaming-stop-leave-active { transition: opacity 120ms ease-in, transform 120ms ease-in; }
.roaming-stop-enter-from, .roaming-stop-leave-to { opacity: 0; transform: scale(0.5); }

.roaming-status-enter-active { transition: opacity 220ms ease-out, transform 360ms var(--spring-soft); }
.roaming-status-leave-active { transition: opacity 90ms ease-in; }
.roaming-status-enter-from { opacity: 0; transform: translateY(6px); }
.roaming-status-leave-to { opacity: 0; }

/* ---------- 类别 ---------- */
.roaming-groups {
  --glide-radius: 14px;
  position: relative;
  display: flex;
  align-self: flex-start;
  max-width: 100%;
  margin: auto 0 12px -10px;

  :deep(.glide-pill.active) { background: rgb(255 255 255 / 0.2); }
}

.roaming-group {
  position: relative;
  height: 28px;
  padding: 0 12px;
  border-radius: 14px;
  font-size: var(--fs-13);
  font-weight: 550;
  white-space: nowrap;
  color: rgb(255 255 255 / 0.76);
  transition: color 160ms ease-out;

  &:hover, &.selected { color: #fff; }
  &:focus-visible { outline-color: #fff; outline-offset: -2px; }
  /* 正在播的类别旁有个亮点，切到别的类别也找得到 */
  &::after {
    content: '';
    position: absolute;
    top: 6px;
    right: 6px;
    width: 4px;
    height: 4px;
    border-radius: 50%;
    background: #fff;
    transform: scale(0);
    transition: transform 260ms var(--spring-pop);
  }
  &.playing::after { transform: none; }
}

/* ---------- 台 ---------- */
.roaming-window { position: relative; margin: 0 calc(-1 * var(--feature-pad)) -4px; }

.roaming-row {
  height: 76px;
  padding: 4px var(--feature-pad);
  @include row.resting-row;
  scrollbar-width: none;
  @include section.edge-fade;
  &::-webkit-scrollbar { display: none; }
}

.roaming-stations {
  display: grid;
  grid-template-rows: repeat(2, 32px);
  grid-auto-flow: column;
  justify-content: start;
  gap: 8px;
  width: max-content;
  &.single { grid-template-rows: 32px; }
}

.roaming-station {
  padding: 0 14px;
  border-radius: 16px;
  background: rgb(255 255 255 / 0.15);
  font-size: var(--fs-13);
  font-weight: 550;
  white-space: nowrap;
  color: #fff;
  transition: background 180ms ease-out, color 180ms ease-out, transform 300ms var(--spring-pop);

  &:hover { background: rgb(255 255 255 / 0.28); }
  &:active { transform: scale(0.94); }
  &[aria-checked='true'] { background: #fff; color: #1b1722; }
  &:focus-visible { outline-color: #fff; }
}

.roaming-page {
  position: absolute;
  top: 0;
  bottom: 0;
  display: grid;
  place-items: center;
  width: 34px;
  color: #fff;
  opacity: 0;
  transition: opacity 160ms ease-out;

  &.prev { left: 0; }
  &.next { right: 0; }
  &.shown { opacity: 0.8; }
  &.shown:hover { opacity: 1; }
  &:focus-visible { outline-color: #fff; outline-offset: -4px; border-radius: 12px; }
  .material-symbols-rounded { font-size: 24px; }
}

/* 换类别时台名依次冒出来 */
.roaming-swap-enter-active .roaming-station {
  transition: opacity 200ms ease-out, transform 380ms var(--spring-pop);
  transition-delay: calc(min(var(--i), 12) * 14ms);
}
.roaming-swap-enter-active { transition: opacity 560ms; }
.roaming-swap-leave-active { transition: opacity 80ms ease-in; }
.roaming-swap-enter-from .roaming-station { opacity: 0; transform: translateY(8px) scale(0.9); }
.roaming-swap-leave-to { opacity: 0; }
</style>
