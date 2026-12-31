<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useLanStore, isValidLanNickname, normalizeLanAddress } from '@/stores/lan'
import { usePlayerStore } from '@/stores/player'
import { LAN_NICKNAME_MAX_LENGTH } from '@/stores/lan/types'
import { coverImageUrl } from '@/utils/bilibiliCover'
import LanRadar from './LanRadar.vue'
import { isImeKey } from '@/modules/shortcuts/imeKey'

const { t } = useI18n()
const lan = useLanStore()
const player = usePlayerStore()

const nicknameDraft = ref(lan.nickname)
const nicknameInvalid = computed(() => !isValidLanNickname(nicknameDraft.value))
const manualAddress = ref('')
const manualTarget = computed(() => normalizeLanAddress(manualAddress.value))
const manualInvalid = computed(() => manualAddress.value.trim() !== '' && !manualTarget.value)
const currentTrack = computed(() => player.currentTrack)
const busy = computed(() => lan.starting || lan.state.phase !== 'IDLE')

function commitNickname() {
  if (!nicknameInvalid.value) lan.nickname = nicknameDraft.value.trim()
}

function create() {
  if (nicknameInvalid.value || !currentTrack.value) return
  commitNickname()
  void lan.host(nicknameDraft.value)
}

function joinNearby(room: { address: string; port: number; key: string }) {
  if (nicknameInvalid.value) return
  commitNickname()
  const host = room.address.includes(':') ? `[${room.address}]` : room.address
  void lan.join(`${host}:${room.port}`, room.key, nicknameDraft.value)
}

function joinManual() {
  if (!manualTarget.value || nicknameInvalid.value) return
  commitNickname()
  void lan.join(manualTarget.value, null, nicknameDraft.value)
}

onMounted(() => { void lan.setDiscovery(true) })
onUnmounted(() => { void lan.setDiscovery(false) })
</script>

<template>
  <div class="lan-lobby">
    <div class="lt-field">
      <label for="lan-nickname">{{ t('listen_together.nickname') }}</label>
      <input
        id="lan-nickname"
        v-model="nicknameDraft"
        type="text"
        class="lt-input"
        :maxlength="LAN_NICKNAME_MAX_LENGTH"
        :placeholder="t('listen_together.nickname_placeholder')"
        :aria-invalid="nicknameInvalid"
        @change="commitNickname"
      />
      <small v-if="nicknameInvalid" class="lt-field-hint error">{{ t('listen_together.invalid_nickname') }}</small>
    </div>

    <section class="lan-create" :class="{ disabled: !currentTrack }">
      <div class="lan-create-cover">
        <img v-if="currentTrack?.coverUrl" :src="coverImageUrl(currentTrack.coverUrl)" alt="" loading="lazy" />
        <span v-else class="material-symbols-rounded">music_note</span>
      </div>
      <div class="lan-create-text">
        <strong>{{ t('lan.create_title') }}</strong>
        <small v-if="currentTrack">{{ t('lan.create_with', { title: currentTrack.title }) }}</small>
        <small v-else>{{ t('lan.create_needs_track') }}</small>
      </div>
      <button class="lt-btn primary compact" :disabled="!currentTrack || nicknameInvalid || busy" @click="create">
        <span class="material-symbols-rounded" :class="{ spinning: lan.starting }">{{ lan.starting ? 'progress_activity' : 'cell_tower' }}</span>
        {{ t('lan.create') }}
      </button>
    </section>

    <section class="lan-nearby">
      <header class="lan-nearby-header">
        <h4>{{ t('lan.nearby') }}</h4>
        <span class="lan-scan-chip" :class="{ live: lan.discovering }">
          <span class="lan-scan-dot" />
          {{ lan.discovering ? t('lan.scanning') : t('lan.scan_paused') }}
        </span>
      </header>
      <Transition name="lan-swap" mode="out-in">
        <TransitionGroup v-if="lan.nearby.length" key="list" tag="ul" name="lan-room" class="lan-room-list">
          <li
            v-for="(room, index) in lan.nearby"
            :key="room.key"
            class="lan-room"
            :style="{ '--stagger': index }"
          >
            <span class="lan-room-badge material-symbols-rounded">podcasts</span>
            <span class="lan-room-text">
              <strong>{{ room.name }}</strong>
              <small>{{ room.address }}:{{ room.port }}</small>
            </span>
            <button class="lt-btn compact" :disabled="nicknameInvalid || busy" @click="joinNearby(room)">
              <span class="material-symbols-rounded">login</span>
              {{ t('lan.join') }}
            </button>
          </li>
        </TransitionGroup>
        <div v-else key="empty" class="lan-nearby-empty">
          <LanRadar :active="lan.discovering" :size="84" />
          <small>{{ lan.discovering ? t('lan.searching_hint') : t('lan.no_rooms') }}</small>
        </div>
      </Transition>
    </section>

    <section class="lt-field">
      <label for="lan-address">{{ t('lan.manual_join') }}</label>
      <div class="lan-manual">
        <input
          id="lan-address"
          v-model="manualAddress"
          type="text"
          class="lt-input"
          inputmode="url"
          spellcheck="false"
          placeholder="192.168.1.20:41235"
          :aria-invalid="manualInvalid"
          @keydown.enter="isImeKey($event) || joinManual()"
        />
        <button class="lt-btn" :disabled="!manualTarget || nicknameInvalid || busy" :title="t('listen_together.join_room')" :aria-label="t('listen_together.join_room')" @click="joinManual">
          <span class="material-symbols-rounded">arrow_forward</span>
        </button>
      </div>
      <small class="lt-field-hint" :class="{ error: manualInvalid }">
        {{ manualInvalid ? t('lan.address_invalid') : t('lan.manual_hint') }}
      </small>
    </section>
  </div>
</template>

<style scoped lang="scss">
.lan-lobby {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.lan-create {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 12px;
  border-radius: var(--radius-lg, 16px);
  background:
    radial-gradient(120% 140% at 0% 0%, color-mix(in srgb, var(--md-primary-container) 70%, transparent), transparent 70%),
    var(--md-surface-container);
  transition: opacity var(--duration-medium) var(--ease-standard);

  &.disabled { opacity: 0.72; }
}

.lan-create-cover {
  width: 48px;
  height: 48px;
  border-radius: 12px;
  overflow: hidden;
  flex-shrink: 0;
  display: grid;
  place-items: center;
  background: var(--md-surface-container-highest);
  color: var(--md-on-surface-variant);
  box-shadow: var(--shadow-1, 0 1px 2px rgb(0 0 0 / 0.2));

  img { width: 100%; height: 100%; object-fit: cover; }
}

.lan-create-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;

  strong { font-size: var(--fs-14, 14px); }
  small {
    color: var(--md-on-surface-variant);
    font-size: var(--fs-12, 12px);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
}

.lan-nearby {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.lan-nearby-header {
  display: flex;
  align-items: center;
  justify-content: space-between;

  h4 {
    margin: 0;
    font-size: var(--fs-13, 13px);
    font-weight: 600;
    color: var(--md-on-surface-variant);
  }
}

.lan-scan-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: var(--fs-12, 12px);
  color: var(--md-on-surface-variant);
}

.lan-scan-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--md-outline);
  transition: background var(--duration-medium) var(--ease-standard);

  .live & {
    background: var(--md-primary);
    animation: lan-dot-pulse 1.6s var(--ease-standard) infinite;
  }
}

.lan-room-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  position: relative;
}

.lan-room {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 10px 10px 12px;
  border-radius: 14px;
  background: var(--md-surface-container);
  transition: background var(--duration-short) var(--ease-standard);

  &:hover { background: var(--md-surface-container-high); }
}

.lan-room-badge {
  width: 36px;
  height: 36px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  font-size: 20px;
  background: var(--md-secondary-container);
  color: var(--md-on-secondary-container);
}

.lan-room-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;

  strong {
    font-size: var(--fs-14, 14px);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  small {
    font-size: var(--fs-12, 12px);
    color: var(--md-on-surface-variant);
    font-variant-numeric: tabular-nums;
  }
}

.lan-nearby-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  padding: 10px 0 6px;
  text-align: center;

  small { color: var(--md-on-surface-variant); font-size: var(--fs-12, 12px); }
}

.lan-manual {
  display: flex;
  gap: 8px;

  .lt-input { flex: 1; font-variant-numeric: tabular-nums; }
  .lt-btn { padding-inline: 14px; }
}

.lan-room-enter-active {
  transition:
    opacity var(--duration-medium) var(--ease-emphasized-decel),
    transform var(--duration-medium) var(--ease-emphasized-decel);
  transition-delay: calc(var(--stagger, 0) * 45ms);
}

.lan-room-leave-active {
  position: absolute;
  inset-inline: 0;
  transition:
    opacity var(--duration-short) var(--ease-emphasized-accel),
    transform var(--duration-short) var(--ease-emphasized-accel);
}

.lan-room-enter-from { opacity: 0; transform: translateY(10px) scale(0.98); }
.lan-room-leave-to { opacity: 0; transform: scale(0.96); }
.lan-room-move { transition: transform var(--duration-medium) var(--ease-emphasized); }

.lan-swap-enter-active,
.lan-swap-leave-active { transition: opacity var(--duration-short) var(--ease-standard); }
.lan-swap-enter-from,
.lan-swap-leave-to { opacity: 0; }

@keyframes lan-dot-pulse {
  0%, 100% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--md-primary) 45%, transparent); }
  50% { box-shadow: 0 0 0 5px transparent; }
}

@media (prefers-reduced-motion: reduce) {
  .lan-room-enter-active,
  .lan-room-leave-active,
  .lan-room-move { transition: none; }
  .live .lan-scan-dot { animation: none; }
}
</style>
