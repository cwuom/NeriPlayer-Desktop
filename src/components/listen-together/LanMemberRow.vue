<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import type { LanMember } from '@/stores/lan/types'

const props = defineProps<{
  member: LanMember
  self: boolean
  expanded: boolean
  adjustable: boolean
  preparing: boolean
}>()
const emit = defineEmits<{ toggle: []; volume: [value: number] }>()
const { t } = useI18n()

const RING = 2 * Math.PI * 19

const initial = computed(() => Array.from(props.member.username.trim())[0]?.toUpperCase() ?? '?')
// 头像色调按成员 ID 稳定分配，在主题色的三个容器色之间轮换
const tone = computed(() => {
  let hash = 0
  for (const char of props.member.clientId) hash = (hash * 31 + char.charCodeAt(0)) >>> 0
  return ['primary', 'secondary', 'tertiary'][hash % 3]
})
const progress = computed(() => {
  if (!props.preparing) return 1
  if (props.member.outputReady || props.member.ready) return 1
  const total = props.member.totalBytes ?? 0
  return total > 0 ? Math.min(1, (props.member.receivedBytes ?? 0) / total) : 0
})
const state = computed(() => {
  if (!props.preparing) return 'idle'
  if (props.member.outputReady) return 'armed'
  return props.member.ready ? 'ready' : 'loading'
})
const stateLabel = computed(() => {
  switch (state.value) {
    case 'armed': return t('lan.member_armed')
    case 'ready': return t('lan.member_ready')
    case 'loading': return t('lan.member_loading')
    default: return ''
  }
})
const rtt = computed(() => Math.round(props.member.rtt ?? 0))
const volume = computed(() => Math.round((props.member.volume ?? 1) * 100))

function onVolume(event: Event) {
  emit('volume', Number((event.target as HTMLInputElement).value) / 100)
}
</script>

<template>
  <li class="lan-member" :class="[state, { expanded, adjustable }]">
    <button class="lan-member-main" :disabled="!adjustable" :aria-expanded="adjustable ? expanded : undefined" @click="emit('toggle')">
      <span class="lan-avatar" :class="tone">
        <svg class="lan-avatar-ring" viewBox="0 0 44 44" aria-hidden="true">
          <circle class="track" cx="22" cy="22" r="19" />
          <circle class="value" cx="22" cy="22" r="19" :stroke-dasharray="RING" :stroke-dashoffset="RING * (1 - progress)" />
        </svg>
        <span class="lan-avatar-letter">{{ initial }}</span>
        <span v-if="member.isAdmin" class="lan-avatar-crown material-symbols-rounded filled">star</span>
      </span>
      <span class="lan-member-text">
        <span class="lan-member-name">
          {{ member.username }}
          <span v-if="self" class="lan-chip">{{ t('lan.me') }}</span>
          <span v-if="member.isAdmin" class="lan-chip host">{{ t('lan.host') }}</span>
        </span>
        <Transition name="lan-fade" mode="out-in">
          <small :key="stateLabel || 'meta'">
            <template v-if="stateLabel">{{ stateLabel }}</template>
            <template v-else>{{ t('lan.member_meta', { rtt, volume }) }}</template>
          </small>
        </Transition>
      </span>
      <span v-if="adjustable" class="material-symbols-rounded lan-member-chevron">expand_more</span>
    </button>
    <div class="lan-member-drawer">
      <div class="lan-member-drawer-inner">
        <span class="material-symbols-rounded">{{ volume === 0 ? 'volume_off' : 'volume_up' }}</span>
        <input
          class="lan-slider"
          type="range"
          min="0"
          max="100"
          :value="volume"
          :tabindex="expanded ? 0 : -1"
          :style="{ '--fill': `${volume}%` }"
          :aria-label="t('lan.device_volume', { name: member.username })"
          @change="onVolume"
        />
        <span class="lan-member-volume">{{ volume }}</span>
      </div>
    </div>
  </li>
</template>

<style scoped lang="scss">
.lan-member {
  list-style: none;
  border-radius: 14px;
  transition: background var(--duration-short) var(--ease-standard);

  &.expanded { background: var(--md-surface-container); }
}

.lan-member-main {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 10px;
  border-radius: 14px;
  text-align: start;
  color: inherit;
  transition: background var(--duration-short) var(--ease-standard);

  &:not(:disabled):hover { background: var(--md-surface-container-high); }
  &:disabled { cursor: default; }
}

.lan-avatar {
  position: relative;
  width: 40px;
  height: 40px;
  flex-shrink: 0;
  display: grid;
  place-items: center;
  border-radius: 50%;
  font-weight: 700;
  font-size: 15px;

  &.primary { background: var(--md-primary-container); color: var(--md-on-primary-container); }
  &.secondary { background: var(--md-secondary-container); color: var(--md-on-secondary-container); }
  &.tertiary { background: var(--md-tertiary-container); color: var(--md-on-tertiary-container); }
}

.lan-avatar-ring {
  position: absolute;
  inset: -4px;
  width: calc(100% + 8px);
  height: calc(100% + 8px);
  transform: rotate(-90deg);
  pointer-events: none;

  circle { fill: none; stroke-width: 2.5; }
  .track { stroke: transparent; transition: stroke var(--duration-medium) var(--ease-standard); }
  .value {
    stroke: transparent;
    stroke-linecap: round;
    transition:
      stroke-dashoffset var(--duration-long) var(--ease-emphasized-decel),
      stroke var(--duration-medium) var(--ease-standard);
  }

  .loading & .track { stroke: color-mix(in srgb, var(--md-outline) 35%, transparent); }
  .loading & .value { stroke: var(--md-primary); }
  .ready & .value { stroke: var(--md-tertiary); }
  .armed & .value { stroke: var(--md-primary); }
}

.armed .lan-avatar { animation: lan-armed 1.4s var(--ease-standard) infinite; }

.lan-avatar-crown {
  position: absolute;
  right: -5px;
  bottom: -4px;
  font-size: 15px;
  color: var(--md-primary);
  background: var(--clean-dialog-surface, var(--md-surface));
  border-radius: 50%;
  padding: 1px;
}

.lan-member-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;

  small {
    font-size: var(--fs-12, 12px);
    color: var(--md-on-surface-variant);
    font-variant-numeric: tabular-nums;
  }
}

.lan-member-name {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: var(--fs-14, 14px);
  font-weight: 600;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.lan-chip {
  font-size: 10.5px;
  font-weight: 600;
  padding: 1px 7px;
  border-radius: var(--radius-full, 999px);
  background: var(--md-surface-container-highest);
  color: var(--md-on-surface-variant);

  &.host { background: var(--md-primary-container); color: var(--md-on-primary-container); }
}

.lan-member-chevron {
  color: var(--md-on-surface-variant);
  transition: transform var(--duration-medium) var(--ease-emphasized);
  .expanded & { transform: rotate(180deg); }
}

.lan-member-drawer {
  display: grid;
  grid-template-rows: 0fr;
  transition: grid-template-rows var(--duration-medium) var(--ease-emphasized);
  .expanded & { grid-template-rows: 1fr; }
}

.lan-member-drawer-inner {
  overflow: hidden;
  display: flex;
  align-items: center;
  gap: 10px;
  padding-inline: 16px 14px;
  opacity: 0;
  transition: opacity var(--duration-short) var(--ease-standard), padding var(--duration-medium) var(--ease-emphasized);

  .expanded & { opacity: 1; padding-block: 2px 12px; }
  .material-symbols-rounded { font-size: 18px; color: var(--md-on-surface-variant); }
  .lan-slider { flex: 1; }
}

.lan-member-volume {
  width: 28px;
  text-align: end;
  font-size: var(--fs-12, 12px);
  font-variant-numeric: tabular-nums;
  color: var(--md-on-surface-variant);
}

@keyframes lan-armed {
  0%, 100% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--md-primary) 40%, transparent); }
  50% { box-shadow: 0 0 0 6px transparent; }
}

@media (prefers-reduced-motion: reduce) {
  .armed .lan-avatar { animation: none; }
}
</style>
