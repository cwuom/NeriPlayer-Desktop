<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useLanStore } from '@/stores/lan'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import { LAN_NUDGE_LIMIT_MS, type LanMember, type LanPermissions } from '@/stores/lan/types'
import { coverImageUrl } from '@/utils/bilibiliCover'
import LanMemberRow from './LanMemberRow.vue'

const { t } = useI18n()
const lan = useLanStore()
const player = usePlayerStore()

const advancedOpen = ref(false)
const permissionsOpen = ref(false)
const expandedMember = ref<string | null>(null)

const phase = computed(() => lan.state.phase)
const statusTone = computed(() => {
  if (phase.value === 'RECONNECTING' || lan.state.audioSuspended) return 'warning'
  if (phase.value === 'CONNECTED') return 'success'
  return 'pending'
})
const statusText = computed(() => {
  if (lan.state.audioSuspended) return t('lan.status.suspended')
  switch (phase.value) {
    case 'CONNECTING': return t('lan.status.connecting')
    case 'SYNCING': return t('lan.status.syncing')
    case 'RECONNECTING': return t('lan.status.reconnecting')
    default: return t('lan.status.synced', { rtt: Math.max(0, Math.round(lan.state.rttMs)) })
  }
})

const address = computed(() => lan.state.address && lan.state.port ? `${lan.state.address}:${lan.state.port}` : '')
const playback = computed(() => lan.playback)
const track = computed(() => player.currentTrack)
const members = computed(() => lan.members)
const readyCount = computed(() => members.value.filter(member => member.ready).length)
const preparing = computed(() => lan.state.preparing || !!playback.value.preparing)
const playing = computed(() => lan.state.outputPlaying)
const waiting = computed(() => lan.state.pendingPlayback !== null || (preparing.value && !!playback.value.playAfterPreparation))
const transfer = computed(() => {
  const { receivedBytes, totalBytes } = lan.state
  return totalBytes > 0 ? Math.min(1, receivedBytes / totalBytes) : null
})
const nowPlayingLabel = computed(() => {
  if (!track.value) return t('lan.nothing_playing')
  if (preparing.value) return t('lan.waiting_members', { ready: readyCount.value, total: members.value.length })
  return playing.value ? t('lan.playing_together') : t('lan.paused')
})

const groupVolume = computed(() => Math.round((lan.room?.volume ?? 1) * 100))
const nudge = computed(() => lan.state.nudgeMs)
const nudgeLabel = computed(() => `${nudge.value > 0 ? '+' : ''}${nudge.value} ms`)

const permissionOptions: { key: keyof LanPermissions; title: string; desc: string }[] = [
  { key: 'playPause', title: 'lan.permission_play', desc: 'lan.permission_play_desc' },
  { key: 'seek', title: 'lan.permission_queue', desc: 'lan.permission_queue_desc' },
  { key: 'volume', title: 'lan.permission_volume', desc: 'lan.permission_volume_desc' },
]

function togglePermission(key: keyof LanPermissions, event: Event) {
  lan.setPermissions({ [key]: (event.target as HTMLInputElement).checked })
}

function canAdjust(member: LanMember) {
  return member.clientId === lan.state.selfId || lan.isHost || (lan.permissions.volume && !!member.isAdmin)
}

function toggleMember(member: LanMember) {
  if (!canAdjust(member)) return
  expandedMember.value = expandedMember.value === member.clientId ? null : member.clientId
}

function setGroupVolume(event: Event) {
  lan.setVolume(Number((event.target as HTMLInputElement).value) / 100)
}

function changeNudge(delta: number) {
  const next = Math.max(-LAN_NUDGE_LIMIT_MS, Math.min(LAN_NUDGE_LIMIT_MS, nudge.value + delta))
  if (next !== nudge.value) lan.nudge(next - nudge.value)
}

async function copyAddress() {
  if (!address.value) return
  try {
    await navigator.clipboard.writeText(address.value)
    useToastStore().success(t('lan.address_copied'))
  } catch {
    useToastStore().error(t('lan.errors.UNKNOWN', { code: 'CLIPBOARD' }))
  }
}
</script>

<template>
  <div class="lan-room-view">
    <section class="lan-hero" :class="statusTone">
      <div class="lan-hero-top">
        <div class="lan-hero-title">
          <span class="lan-hero-eyebrow">{{ lan.isHost ? t('lan.you_host') : t('lan.room_of', { name: lan.room?.name ?? '' }) }}</span>
          <strong>{{ lan.room?.name ?? t('lan.connecting_room') }}</strong>
        </div>
        <span class="lan-status-pill" :class="statusTone" role="status" aria-live="polite">
          <span class="lan-status-dot" />
          <Transition name="lan-fade" mode="out-in">
            <span :key="statusText">{{ statusText }}</span>
          </Transition>
        </span>
      </div>
      <button v-if="lan.isHost && address" class="lan-address" :title="t('lan.copy_address')" @click="copyAddress">
        <span class="material-symbols-rounded">lan</span>
        <span class="lan-address-value">{{ address }}</span>
        <span class="material-symbols-rounded lan-address-copy">content_copy</span>
      </button>
    </section>

    <section class="lan-now">
      <div class="lan-now-cover" :class="{ playing }">
        <img v-if="track?.coverUrl" :src="coverImageUrl(track.coverUrl)" alt="" />
        <span v-else class="material-symbols-rounded">album</span>
      </div>
      <div class="lan-now-text">
        <strong>{{ track?.title ?? '—' }}</strong>
        <small>{{ track?.artist ?? '' }}</small>
        <Transition name="lan-fade" mode="out-in">
          <span :key="nowPlayingLabel" class="lan-now-state" :class="{ preparing }">{{ nowPlayingLabel }}</span>
        </Transition>
      </div>
      <div class="lan-now-controls">
        <button class="lan-icon-btn" :disabled="!lan.canEditQueue" :aria-label="t('lan.previous')" @click="player.previous()">
          <span class="material-symbols-rounded">skip_previous</span>
        </button>
        <button
          class="lan-play-btn"
          :class="{ waiting }"
          :disabled="!lan.canTogglePlayback || !track"
          :aria-label="playing ? t('lan.pause') : t('lan.play')"
          @click="player.togglePlayPause()"
        >
          <span class="lan-play-ring" />
          <Transition name="lan-icon" mode="out-in">
            <span :key="playing ? 'pause' : 'play'" class="material-symbols-rounded filled">{{ playing ? 'pause' : 'play_arrow' }}</span>
          </Transition>
        </button>
        <button class="lan-icon-btn" :disabled="!lan.canEditQueue" :aria-label="t('lan.next')" @click="player.next()">
          <span class="material-symbols-rounded">skip_next</span>
        </button>
      </div>
      <div class="lan-progress" :class="{ visible: preparing }" aria-hidden="true">
        <span class="lan-progress-bar" :class="{ indeterminate: transfer === null }" :style="{ '--p': transfer ?? 0 }" />
      </div>
    </section>

    <section class="lan-volume">
      <span class="material-symbols-rounded">{{ groupVolume === 0 ? 'volume_off' : 'speaker_group' }}</span>
      <div class="lan-volume-text">
        <span>{{ t('lan.group_volume') }}</span>
        <small>{{ lan.canSetGroupVolume ? t('lan.group_volume_desc') : t('lan.group_volume_locked') }}</small>
      </div>
      <input
        class="lan-slider"
        type="range"
        min="0"
        max="100"
        :value="groupVolume"
        :disabled="!lan.canSetGroupVolume"
        :style="{ '--fill': `${groupVolume}%` }"
        :aria-label="t('lan.group_volume')"
        @change="setGroupVolume"
      />
    </section>

    <section class="lt-section">
      <h4>{{ t('listen_together.members') }} · {{ members.length }}</h4>
      <TransitionGroup tag="ul" name="lan-member" class="lan-member-list">
        <LanMemberRow
          v-for="member in members"
          :key="member.clientId"
          :member="member"
          :self="member.clientId === lan.state.selfId"
          :expanded="expandedMember === member.clientId"
          :adjustable="canAdjust(member)"
          :preparing="preparing"
          @toggle="toggleMember(member)"
          @volume="value => lan.setVolume(value, member.clientId)"
        />
      </TransitionGroup>
    </section>

    <section v-if="lan.isHost" class="lan-collapsible" :class="{ open: permissionsOpen }">
      <button class="lan-collapsible-head" :aria-expanded="permissionsOpen" @click="permissionsOpen = !permissionsOpen">
        <span class="material-symbols-rounded">admin_panel_settings</span>
        <span>{{ t('lan.member_permissions') }}</span>
        <span class="material-symbols-rounded lan-chevron">expand_more</span>
      </button>
      <div class="lan-collapsible-body">
        <div class="lan-collapsible-inner lt-setting-list">
          <label v-for="option in permissionOptions" :key="option.key" class="lt-setting-row">
            <span class="lt-setting-text">
              <span class="lt-setting-title">{{ t(option.title) }}</span>
              <span class="lt-setting-desc">{{ t(option.desc) }}</span>
            </span>
            <span class="m3-switch">
              <input type="checkbox" :checked="lan.permissions[option.key]" @change="togglePermission(option.key, $event)" />
              <span class="track"><span class="thumb">
                <span v-if="lan.permissions[option.key]" class="material-symbols-rounded">check</span>
              </span></span>
            </span>
          </label>
        </div>
      </div>
    </section>

    <section class="lan-collapsible" :class="{ open: advancedOpen }">
      <button class="lan-collapsible-head" :aria-expanded="advancedOpen" @click="advancedOpen = !advancedOpen">
        <span class="material-symbols-rounded">tune</span>
        <span>{{ t('lan.advanced') }}</span>
        <span class="material-symbols-rounded lan-chevron">expand_more</span>
      </button>
      <div class="lan-collapsible-body">
        <div class="lan-collapsible-inner lan-advanced">
          <div class="lan-nudge">
            <div class="lan-nudge-text">
              <span>{{ t('lan.nudge') }}</span>
              <small>{{ t('lan.nudge_desc') }}</small>
            </div>
            <div class="lan-nudge-stepper">
              <button class="lan-step" :aria-label="t('lan.nudge_later')" @click="changeNudge(-10)">−</button>
              <Transition name="lan-tick" mode="out-in">
                <span :key="nudge" class="lan-nudge-value" :class="{ zero: nudge === 0 }">{{ nudgeLabel }}</span>
              </Transition>
              <button class="lan-step" :aria-label="t('lan.nudge_earlier')" @click="changeNudge(10)">+</button>
            </div>
          </div>
          <div class="lan-advanced-actions">
            <button class="lt-btn compact" :disabled="nudge === 0" @click="changeNudge(-nudge)">
              <span class="material-symbols-rounded">restart_alt</span>{{ t('lan.nudge_reset') }}
            </button>
            <button class="lt-btn compact" @click="lan.resync()">
              <span class="material-symbols-rounded">sync</span>{{ t('lan.resync') }}
            </button>
          </div>
          <small class="lan-footnote">{{ t('lan.sync_footnote') }}</small>
        </div>
      </div>
    </section>

    <button class="lt-btn danger lt-leave" @click="lan.leave()">
      <span class="material-symbols-rounded">{{ lan.isHost ? 'cancel' : 'logout' }}</span>
      {{ lan.isHost ? t('lan.destroy_room') : t('lan.leave_room') }}
    </button>
  </div>
</template>

<style scoped lang="scss" src="./lanRoomView.scss"></style>
