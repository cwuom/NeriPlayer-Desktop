<script setup lang="ts">
// 私人漫游的调台：按类别分波段，每个模式是刻度上的一个台，点哪个就从哪个开始播，指针停在正在播的台上
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useScrollRow } from '@/composables/useScrollRow'
import { moveRovingFocus, syncRovingTabStop } from '@/modules/layout/rovingFocus'
import {
  ROAMING_GROUPS, roamingModeTitleKey, roamingModesOf, type RoamingGroup, type RoamingMode,
} from '@/modules/netease/roamingModes'
import { useRoamingStore } from '@/stores/roaming'

const roaming = useRoamingStore()
const { t, te } = useI18n()

/** 一行放不下这么多台名时上下错开，两行共用同一排刻度 */
const STAGGER_FROM = 10

const band = ref<RoamingGroup>(roaming.activeMode?.group ?? 'mode')
const stations = computed(() => roamingModesOf(band.value))
const staggered = computed(() => stations.value.length > STAGGER_FROM)
const activeIndex = computed(() => stations.value.findIndex(mode => mode.id === roaming.activeMode?.id))
const pointing = ref(false)
/** 离开后仍记着上次的位置，预览指针原地淡出，不会滑回开头 */
const pointedIndex = ref(0)
const scaleRef = ref<HTMLElement | null>(null)
const { canPrev, canNext, updateEdges, page } = useScrollRow(scaleRef)
/** 指针停的台：在播的那个；整台没开时停在第一个，也就是按「开始漫游」会播的那个；正在播别的波段时收起 */
const needleIndex = computed(() => roaming.activeMode ? activeIndex.value : 0)
const lit = computed(() => activeIndex.value >= 0)

const status = computed(() => {
  if (!roaming.activeMode) return t('roaming.idle')
  return t(roaming.starting ? 'roaming.starting' : 'roaming.active', { mode: roaming.activeTitle })
})

const positionOf = (index: number) => ({ '--at': `${((index + 0.5) / stations.value.length) * 100}%` })
const descriptionOf = (mode: RoamingMode) => te(`roaming.descriptions.${mode.id}`) ? t(`roaming.descriptions.${mode.id}`) : ''

function pointAt(index: number) {
  pointedIndex.value = index
  pointing.value = true
}

function toggle() {
  if (roaming.activeMode) roaming.stop()
  else roaming.start(stations.value[0])
}

// 在播放页换了模式，调台跟着转到那个波段
watch(() => roaming.activeMode, mode => { if (mode) band.value = mode.group })
watch([band, activeIndex], () => {
  pointing.value = false
  void nextTick(centerActive)
})
// 换波段时新的一排台等旧的淡出后才进来，那时再居中一次（见模板的 @enter）
onMounted(centerActive)

function centerActive() {
  const scale = scaleRef.value
  const station = scale?.querySelector<HTMLElement>('[aria-checked="true"]')
  // 只滚刻度条，不用 scrollIntoView：调台在屏幕外时它会带着整个首页一起滚
  if (scale && station) scale.scrollTo({ left: station.offsetLeft - (scale.clientWidth - station.offsetWidth) / 2, behavior: 'smooth' })
}
</script>

<template>
  <section class="roaming-dial" :class="{ on: roaming.activeMode, starting: roaming.starting }" :aria-label="t('roaming.title')">
    <header class="dial-head">
      <button
        type="button"
        class="dial-power"
        :disabled="roaming.starting"
        :title="t(roaming.activeMode ? 'roaming.stop' : 'roaming.start')"
        :aria-label="t(roaming.activeMode ? 'roaming.stop' : 'roaming.start')"
        @click="toggle"
      >
        <Transition name="dial-swap" mode="out-in">
          <span :key="roaming.activeMode ? 'stop' : 'play'" class="material-symbols-rounded filled">{{ roaming.activeMode ? 'stop' : 'play_arrow' }}</span>
        </Transition>
      </button>
      <h2 class="dial-title">{{ t('roaming.title') }}</h2>
      <Transition name="dial-swap" mode="out-in">
        <p :key="status" class="dial-status" role="status">{{ status }}</p>
      </Transition>
      <div class="dial-bands" role="group" :aria-label="t('roaming.bands')">
        <button
          v-for="group in ROAMING_GROUPS"
          :key="group"
          type="button"
          class="dial-band"
          :class="{ selected: band === group, playing: roaming.activeMode?.group === group }"
          :aria-pressed="band === group"
          @click="band = group"
        >{{ t(`roaming.groups.${group}`) }}</button>
      </div>
    </header>

    <div class="dial-window">
      <div ref="scaleRef" class="dial-scale" :class="{ 'fade-start': canPrev, 'fade-end': canNext }" @scroll.passive="updateEdges">
        <Transition name="dial-swap" mode="out-in" @enter="centerActive">
          <div
            :key="band"
            class="dial-stations"
            :class="{ staggered, described: band === 'mode' }"
            :style="{ '--count': stations.length }"
            role="radiogroup"
            :aria-label="t(`roaming.groups.${band}`)"
            @focusin="syncRovingTabStop"
            @keydown="moveRovingFocus($event, { axis: 'horizontal' })"
            @mouseleave="pointing = false"
            @focusout="pointing = false"
          >
            <button
              v-for="(mode, index) in stations"
              :key="mode.id"
              type="button"
              class="dial-station"
              data-rove
              role="radio"
              :tabindex="index === Math.max(0, activeIndex) ? 0 : -1"
              :aria-checked="index === activeIndex"
              @mouseenter="pointAt(index)"
              @focus="pointAt(index)"
              @click="roaming.start(mode)"
            >
              <span class="station-name">{{ t(roamingModeTitleKey(mode)) }}</span>
              <span v-if="descriptionOf(mode)" class="station-desc">{{ descriptionOf(mode) }}</span>
            </button>
            <span class="dial-ghost" :class="{ shown: pointing && pointedIndex !== activeIndex }" :style="positionOf(pointedIndex)" aria-hidden="true" />
            <span class="dial-needle" :class="{ lit, shown: needleIndex >= 0 }" :style="positionOf(Math.max(0, needleIndex))" aria-hidden="true" />
          </div>
        </Transition>
      </div>
      <button type="button" class="dial-page prev" :class="{ shown: canPrev }" :inert="!canPrev" :aria-label="t('home.previous_page')" @click="page(-1)">
        <span class="material-symbols-rounded" aria-hidden="true">chevron_left</span>
      </button>
      <button type="button" class="dial-page next" :class="{ shown: canNext }" :inert="!canNext" :aria-label="t('home.next_page')" @click="page(1)">
        <span class="material-symbols-rounded" aria-hidden="true">chevron_right</span>
      </button>
    </div>
  </section>
</template>

<style scoped lang="scss">
@use './homeSection.scss' as section;

.roaming-dial {
  position: relative;
  padding: 10px 14px 0;
  border-radius: var(--radius-lg);
  background: color-mix(in srgb, var(--md-on-surface) 3.5%, transparent);
  box-shadow: inset 0 0 0 1px var(--hairline);
}

.dial-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px 10px;
}

.dial-power {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 34px;
  height: 28px;
  border-radius: var(--radius-sm);
  background: var(--md-primary);
  color: var(--md-on-primary);
  transition: background var(--duration-short), opacity var(--duration-short);

  .material-symbols-rounded { font-size: 20px; }
  &:hover:not(:disabled) { background: color-mix(in srgb, var(--md-on-surface) 14%, var(--md-primary)); }
  &:disabled { opacity: 0.55; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
}

.dial-title {
  font-size: calc(15px * var(--text-scale));
  font-weight: 650;
  letter-spacing: var(--tracking-title);
}

.dial-status {
  flex: 1 1 120px;
  min-width: 0;
  overflow: hidden;
  font-size: var(--fs-12);
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--md-on-surface-variant);
}

.dial-bands { display: flex; }

.dial-band {
  position: relative;
  height: 28px;
  padding: 0 10px;
  border-radius: var(--radius-xs);
  font-size: var(--fs-13);
  white-space: nowrap;
  color: var(--md-on-surface-variant);
  transition: color var(--duration-short), background var(--duration-short);

  /* 选中的波段下面一小段线；正在播的波段名字旁有个亮点，切到别的波段也看得到 */
  &::after {
    content: '';
    position: absolute;
    left: 10px;
    right: 10px;
    bottom: 1px;
    height: 2px;
    border-radius: 1px;
    background: currentColor;
    transform: scaleX(0);
    transition: transform 220ms var(--ease-emphasized);
  }
  &::before {
    content: '';
    position: absolute;
    top: 6px;
    right: 4px;
    width: 4px;
    height: 4px;
    border-radius: 50%;
    background: var(--md-primary);
    opacity: 0;
    transition: opacity var(--duration-short);
  }

  &:hover { color: var(--md-on-surface); background: var(--state-hover); }
  &.selected { color: var(--md-on-surface); font-weight: 600; &::after { transform: none; } }
  &.playing::before { opacity: 1; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.dial-window { position: relative; margin: 4px -14px 0; }

/* 台放不下时才出现，盖在淡出的那一端 */
.dial-page {
  position: absolute;
  top: 2px;
  bottom: 12px;
  display: grid;
  place-items: center;
  width: 30px;
  color: var(--md-on-surface);
  opacity: 0;
  transition: opacity var(--duration-short);

  &.prev { left: 0; }
  &.next { right: 0; }
  &.shown { opacity: 0.7; }
  &.shown:hover { opacity: 1; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -3px; border-radius: var(--radius-sm); }
  .material-symbols-rounded { font-size: 22px; }
}

.dial-scale {
  padding: 0 14px;
  overflow-x: auto;
  @include section.edge-fade;
  scrollbar-width: none;
  &::-webkit-scrollbar { display: none; }
}

/* 台名在上、刻度在下；细刻度铺满整条，每个台自己有一根长刻度 */
.dial-stations {
  position: relative;
  display: grid;
  grid-template-columns: repeat(var(--count), minmax(0, 1fr));
  min-width: calc(var(--count) * 62px);
  height: 74px;
  background:
    repeating-linear-gradient(90deg, color-mix(in srgb, var(--md-on-surface) 20%, transparent) 0 1px, transparent 1px 8px)
    0 100% / 100% 6px no-repeat;

  &.staggered { min-width: calc(var(--count) * 44px); }
  /* 日文台名长得多，隔行仍会碰到，间距放宽 */
  &.staggered:lang(ja) { min-width: calc(var(--count) * 54px); }
  &.described { height: 80px; }
}

.dial-station {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  min-width: 0;
  padding-top: 10px;
  color: var(--md-on-surface-variant);
  transition: color var(--duration-short);

  &::after {
    content: '';
    position: absolute;
    left: 50%;
    bottom: 0;
    width: 1px;
    height: 14px;
    background: color-mix(in srgb, var(--md-on-surface) 45%, transparent);
  }

  .staggered & { padding-top: 6px; }
  .staggered &:nth-of-type(even) { padding-top: 28px; }

  &:hover { color: var(--md-on-surface); }
  &[aria-checked='true'] { color: var(--md-on-surface); .station-name { font-weight: 650; } }
  &:focus-visible { outline: none; color: var(--md-on-surface); .station-name { box-shadow: 0 0 0 2px var(--md-primary); } }
}

.station-name {
  padding: 0 4px;
  border-radius: var(--radius-xs);
  font-size: var(--fs-13);
  line-height: 20px;
  white-space: nowrap;
}

.station-desc {
  max-width: 100%;
  overflow: hidden;
  font-size: var(--fs-11);
  line-height: 16px;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--md-on-surface-variant);
}

.dial-needle,
.dial-ghost {
  position: absolute;
  left: var(--at);
  bottom: 0;
  pointer-events: none;
  opacity: 0;
}

/* 换台时略微冲过头再停稳，像拨动的指针 */
.dial-needle {
  width: var(--needle-width);
  height: 24px;
  margin-left: calc(var(--needle-width) / -2);
  border-radius: 2px 2px 0 0;
  background: color-mix(in srgb, var(--md-on-surface) 38%, transparent);
  transition:
    left 420ms cubic-bezier(0.34, 1.36, 0.64, 1), height 260ms var(--ease-emphasized),
    opacity var(--duration-short), background var(--duration-short);

  &.shown { opacity: 1; }
  &.lit { height: 28px; background: var(--md-primary); }
  .starting &.lit { animation: dial-search 520ms ease-in-out infinite alternate; }
}
@keyframes dial-search { from { opacity: 1; } to { opacity: 0.3; } }

.dial-ghost {
  width: 1px;
  height: 24px;
  background: var(--md-primary);
  transition: left 160ms var(--ease-standard), opacity var(--duration-short);
  &.shown { opacity: 0.75; }
}

.dial-swap-enter-active { transition: opacity 160ms var(--ease-decelerate); }
.dial-swap-leave-active { transition: opacity 80ms var(--ease-accelerate); }
.dial-swap-enter-from, .dial-swap-leave-to { opacity: 0; }

@media (prefers-reduced-motion: reduce) {
  .dial-needle, .dial-ghost { transition: opacity var(--duration-short); }
  .starting .dial-needle.lit { animation: none; }
}
</style>
