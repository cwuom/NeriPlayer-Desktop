<script setup lang="ts">
// 折线、面积和圆环图
import { computed, ref, useId } from 'vue'
import {
  areaPath, chartInk, chartNumber, chartPoints, chartRange, chartWords, donutArcs, labelStep, linePath, pointX, shownLabels,
} from '@/modules/mods/page/chart'
import type { ChartBlock } from '@/modules/mods/page/model'
import { useWidth } from './scene'

const props = defineProps<{ block: ChartBlock }>()
/** 上面一格留给最高的刻度，字宽按一个汉字估 */
const [TOP, CHAR_WIDTH, LABEL_GAP, MOST_DOTS, MOST_LEGEND] = [8, 11, 12, 14, 8]
const LINES = [0, 1, 2, 3]
const [RING, RADIUS] = [14, 43]
const TURN = 2 * Math.PI * RADIUS

const element = ref<HTMLElement | null>(null)
const width = useWidth(element)
const id = useId()

const range = computed(() => chartRange(props.block))
const lines = computed(() => props.block.series.map((series, index) => {
  const points = chartPoints(series.values, range.value, width.value, props.block.height)
  return {
    ink: chartInk(series.color, index), line: linePath(points), area: areaPath(points, props.block.height),
    dots: points.length <= MOST_DOTS ? points : [], fill: `${id}-${index}`,
  }
}))
const ticks = computed(() => {
  const { low, high } = range.value
  return LINES.map(line => ({ y: props.block.height * line / 3, text: chartNumber(high - (high - low) * line / 3) + props.block.unit }))
})
const labels = computed(() => {
  const { labels: given } = props.block
  const each = Math.max(0, ...given.map(label => label.length)) * CHAR_WIDTH + LABEL_GAP
  return shownLabels(given, labelStep(given.length, each, width.value)).map(({ text, index }) => ({ text, x: pointX(index, given.length, width.value) }))
})

const arcs = computed(() => donutArcs(props.block).map(({ from, length }, index) => ({
  ink: chartInk(props.block.slices[index].color, index), dash: `${length * TURN} ${TURN}`, offset: -from * TURN,
})))
const legend = computed(() => {
  const { kind, series, slices, unit } = props.block
  const items = kind === 'donut'
    ? slices.map(slice => ({ title: slice.title, value: slice.label || chartNumber(slice.value) + unit, color: slice.color }))
    : series.map(line => ({ title: line.title, value: '', color: line.color }))
  return items.slice(0, MOST_LEGEND).map((item, index) => ({ ...item, ink: chartInk(item.color, index) })).filter(item => item.title)
})
const showsLegend = computed(() => props.block.legend && legend.value.length > (props.block.kind === 'donut' ? 0 : 1))
</script>

<template>
  <div class="page-chart" :class="block.kind" role="img" :aria-label="chartWords(block)">
    <div v-if="block.kind === 'donut'" class="ring" :style="{ width: `${Math.min(block.height, 168)}px` }">
      <svg viewBox="0 0 100 100">
        <circle class="track" cx="50" cy="50" :r="RADIUS" fill="none" :stroke-width="RING" />
        <circle
          v-for="(arc, index) in arcs"
          :key="index"
          cx="50"
          cy="50"
          :r="RADIUS"
          fill="none"
          :stroke-width="RING"
          :style="{ stroke: arc.ink }"
          :stroke-dasharray="arc.dash"
          :stroke-dashoffset="arc.offset"
          transform="rotate(-90 50 50)"
        />
      </svg>
      <span v-if="block.center" class="center">{{ block.center }}</span>
    </div>
    <div v-else class="plot">
      <div ref="element" class="canvas" :style="{ height: `${block.height + TOP * 2}px` }">
        <svg v-if="width" :width="width" :height="block.height + TOP * 2" :viewBox="`0 ${-TOP} ${width} ${block.height + TOP * 2}`">
          <line v-for="tick in ticks" :key="tick.y" class="grid" x1="0" :x2="width" :y1="tick.y" :y2="tick.y" />
          <template v-for="line in lines" :key="line.fill">
            <template v-if="block.kind === 'area'">
              <linearGradient :id="line.fill" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0" :style="{ stopColor: line.ink, stopOpacity: 0.36 }" /><stop offset="1" :style="{ stopColor: line.ink, stopOpacity: 0 }" />
              </linearGradient>
              <path :d="line.area" :fill="`url(#${line.fill})`" />
            </template>
            <path class="line" :d="line.line" :style="{ stroke: line.ink }" />
            <circle v-for="(dot, index) in line.dots" :key="index" :cx="dot.x" :cy="dot.y" r="3" :style="{ fill: line.ink }" />
          </template>
        </svg>
        <div v-if="labels.length" class="labels">
          <span v-for="(label, index) in labels" :key="index" :style="{ left: `${label.x}px` }">{{ label.text }}</span>
        </div>
      </div>
      <div class="ticks" :style="{ height: `${block.height + TOP * 2}px` }"><span v-for="tick in ticks" :key="tick.y">{{ tick.text }}</span></div>
    </div>
    <ul v-if="showsLegend" class="legend">
      <li v-for="(item, index) in legend" :key="index">
        <span class="dot" :style="{ background: item.ink }" /><span class="name">{{ item.title }}</span><span v-if="item.value" class="value">{{ item.value }}</span>
      </li>
    </ul>
  </div>
</template>

<style scoped lang="scss">
.page-chart { padding: 14px 16px; font-size: var(--fs-12); }
.donut { display: flex; flex-wrap: wrap; align-items: center; gap: 16px 24px; }
.ring { position: relative; flex-shrink: 0; max-width: 100%; }
.ring svg { display: block; width: 100%; }
.track { stroke: color-mix(in srgb, var(--md-on-surface) 6%, transparent); }
.center { position: absolute; inset: 0; display: flex; align-items: center; justify-content: center; padding: 26%; font-size: var(--fs-15); font-weight: 700; line-height: 1.25; text-align: center; overflow-wrap: anywhere; }

.plot { display: flex; gap: 10px; }
.canvas { position: relative; flex: 1; min-width: 0; margin-bottom: 20px; }
.canvas svg { position: absolute; top: 0; left: 0; overflow: visible; }
.grid { stroke: color-mix(in srgb, var(--md-on-surface) 9%, transparent); stroke-width: 1; }
.line { fill: none; stroke-width: 2.5; stroke-linecap: round; stroke-linejoin: round; }
.labels span { position: absolute; top: calc(100% + 2px); color: var(--page-ink-soft); white-space: nowrap; transform: translateX(-50%); }
.labels span:first-child { transform: none; }
.labels span:last-child:not(:first-child) { transform: translateX(-100%); }
.ticks { display: flex; flex-direction: column; justify-content: space-between; flex-shrink: 0; margin: 0; color: var(--page-ink-soft); font-variant-numeric: tabular-nums; line-height: 16px; }

.legend { display: flex; flex-wrap: wrap; gap: 6px 16px; min-width: 0; margin: 8px 0 0; padding: 0; list-style: none; }
.legend li { display: flex; align-items: center; gap: 7px; min-width: 0; }
.donut .legend { flex: 1 1 140px; flex-direction: column; margin: 0; }
.dot { flex-shrink: 0; width: 9px; height: 9px; border-radius: 50%; }
.name { min-width: 0; overflow-wrap: anywhere; }
.value { margin-left: auto; color: var(--page-ink-soft); font-variant-numeric: tabular-nums; }
</style>
