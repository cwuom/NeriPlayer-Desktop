<script setup lang="ts">
import { ref, computed, watch, onMounted, onUnmounted } from 'vue'
import { useListenTogetherStore } from '@/stores/listenTogether'
import {
  LT_NICKNAME_MAX_LENGTH,
  isValidLtNickname,
  parseLtInvite,
  type ListenTogetherRoomSettings,
} from '@/stores/listenTogether/protocol'
import { useI18n } from 'vue-i18n'
import { useLanStore } from '@/stores/lan'
import { useDialogFocus } from '@/composables/useDialogFocus'
import LanLobby from './listen-together/LanLobby.vue'
import LanRoomView from './listen-together/LanRoomView.vue'
import { isImeKey } from '@/modules/shortcuts/imeKey'

const props = defineProps<{ open: boolean }>()
const emit = defineEmits<{ 'update:open': [value: boolean] }>()

const lt = useListenTogetherStore()
const lan = useLanStore()
const { t } = useI18n()

// 「云端」「局域网」两个页签：打开时默认停在当前房间所属的页签，否则沿用上次的选择
type PanelTab = 'cloud' | 'lan'
const TAB_STORAGE_KEY = 'lt-panel-tab'
const tab = ref<PanelTab>(localStorage.getItem(TAB_STORAGE_KEY) === 'lan' ? 'lan' : 'cloud')
const tabTransition = ref('lt-pane-forward')
const cloudBusy = computed(() => lt.isConnected || lt.connectionState === 'connecting' || !!lt.roomId)

function selectTab(next: PanelTab) {
  if (next === tab.value) return
  tabTransition.value = next === 'lan' ? 'lt-pane-forward' : 'lt-pane-back'
  tab.value = next
  localStorage.setItem(TAB_STORAGE_KEY, next)
}

function handleTabKey(event: KeyboardEvent) {
  if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
  event.preventDefault()
  selectTab(tab.value === 'cloud' ? 'lan' : 'cloud')
}

// 页签内容高度变化时由外层平滑过渡，而不是跳变
const stageInner = ref<HTMLElement | null>(null)
const stageHeight = ref<number | null>(null)
let stageObserver: ResizeObserver | null = null
watch(stageInner, element => {
  stageObserver?.disconnect()
  if (!element) return
  stageObserver = new ResizeObserver(() => { stageHeight.value = element.offsetHeight })
  stageObserver.observe(element)
})
// 编辑草稿不读取默认名回退，避免删空时被重新填入
const nicknameDraft = ref(lt.nickname)
const nicknameInvalid = computed(() => !isValidLtNickname(nicknameDraft.value))
watch(nicknameDraft, value => { lt.nickname = value.trim() })

function close() {
  emit('update:open', false)
}

const panelRef = ref<HTMLElement>()
const { keepTabInside } = useDialogFocus(() => props.open, panelRef)

function handleKeydown(event: KeyboardEvent) {
  if (!props.open || event.key !== 'Escape' || event.defaultPrevented || isImeKey(event)) return
  // 消费掉 ESC, 阻止全局快捷键继续关闭下层 (对齐 Android 返回语义)
  event.preventDefault()
  close()
}

// 服务端只认带密钥的邀请，单独的房间号无法加入，因此入口只收邀请信息
const inviteText = ref('')
let autoFilledInvite = ''
const invite = computed(() => parseLtInvite(inviteText.value))
const inviteInvalid = computed(() => inviteText.value.trim() !== '' && !invite.value)

type RoomSettingKey = keyof ListenTogetherRoomSettings

const roomSettingOptions: { key: RoomSettingKey; title: string; desc: string }[] = [
  { key: 'allowMemberControl', title: 'listen_together.allow_member_control', desc: 'listen_together.allow_member_control_desc' },
  { key: 'autoPauseOnMemberChange', title: 'listen_together.auto_pause_on_change', desc: 'listen_together.auto_pause_on_change_desc' },
  { key: 'shareAudioLinks', title: 'listen_together.share_audio_links', desc: 'listen_together.share_audio_links_desc' },
]

function toggleRoomSetting(key: RoomSettingKey, event: Event) {
  void lt.updateRoomSettings({ [key]: (event.target as HTMLInputElement).checked })
}

const nowTick = ref(Date.now())
let nowTimer: ReturnType<typeof setInterval> | null = null
const CONTROLLER_GRACE_PERIOD_MS = 10 * 60 * 1000

const statusColor = computed(() => {
  switch (lt.connectionState) {
    case 'connected': return 'var(--md-primary)'
    case 'connecting': return 'var(--md-tertiary)'
    default: return 'var(--md-outline)'
  }
})

const statusText = computed(() => {
  switch (lt.connectionState) {
    case 'connected': return t('listen_together.connected')
    case 'connecting': return lt.roomId ? t('listen_together.reconnecting') : t('listen_together.connecting')
    default: return t('listen_together.disconnected')
  }
})

const roomStatusText = computed(() => {
  switch (lt.roomState?.roomStatus) {
    case 'controller_offline': return t('listen_together.room_status_controller_offline')
    case 'closed': return t('listen_together.room_status_closed')
    default: return t('listen_together.room_status_active')
  }
})

const roomStatusTone = computed(() => {
  switch (lt.roomState?.roomStatus) {
    case 'controller_offline': return 'warning'
    case 'closed': return 'danger'
    default: return 'success'
  }
})

const controllerOfflineHint = computed(() => {
  const offlineSince = lt.roomState?.controllerOfflineSince
  if (!offlineSince || lt.roomState?.roomStatus !== 'controller_offline') return ''

  const remainingMs = Math.max(0, offlineSince + CONTROLLER_GRACE_PERIOD_MS - nowTick.value)
  const remainingMinutes = Math.max(1, Math.ceil(remainingMs / 60_000))
  return t('listen_together.controller_offline_detail', { minutes: remainingMinutes })
})

const latestSyncLabel = computed(() => {
  const eventType = lt.lastSyncEventType
  switch (eventType) {
    case 'PLAY': return t('listen_together.sync_play')
    case 'PAUSE': return t('listen_together.sync_pause')
    case 'SEEK': return t('listen_together.sync_seek')
    case 'SET_TRACK': return t('listen_together.sync_track')
    case 'UPDATE_SETTINGS': return t('listen_together.sync_settings')
    case 'HEARTBEAT': return t('listen_together.sync_heartbeat')
    case 'ROOM_RESUMED':
    case 'RECONNECTED':
      return t('listen_together.sync_reconnected')
    case 'ROOM_SUSPENDED':
      return t('listen_together.sync_suspended')
    case 'INITIAL_STATE':
    case 'WELCOME':
    case 'STATE_SYNC':
      return t('listen_together.sync_state')
    default:
      return eventType || t('listen_together.sync_unknown')
  }
})

const latestSyncTime = computed(() => formatRelativeTime(lt.lastSyncAt))
const latestRoomUpdateTime = computed(() => formatRelativeTime(lt.roomState?.updatedAt))
const controllerHeartbeatTime = computed(() => formatRelativeTime(lt.roomState?.controllerHeartbeatAt))

const connectedBanner = computed(() => {
  if (lt.roomState?.roomStatus === 'controller_offline') {
    return {
      tone: 'warning',
      icon: 'wifi_off',
      title: t('listen_together.controller_offline'),
      desc: controllerOfflineHint.value,
    }
  }

  if (lt.lastSyncEventType === 'ROOM_RESUMED' || lt.lastSyncEventType === 'RECONNECTED') {
    return {
      tone: 'success',
      icon: 'sync',
      title: t('listen_together.sync_reconnected'),
      desc: lt.lastReconnectAt ? formatRelativeTime(lt.lastReconnectAt) : '',
    }
  }

  return null
})

function handleCreate() {
  if (nicknameInvalid.value) return
  lt.nickname = nicknameDraft.value.trim()
  void lt.createRoom()
}

function handleJoin() {
  const target = invite.value
  if (!target || nicknameInvalid.value) return
  lt.nickname = nicknameDraft.value.trim()
  // 邀请里的服务器只用于这次加入，不改写设置里的服务器地址
  void lt.joinRoom(target.roomId, target.joinSecret, target.baseUrl)
}

function handleLeave() {
  void lt.leaveRoom()
}

// 剪贴板里的新邀请只替换上次自动填入的内容，不覆盖用户手动输入
async function checkClipboard() {
  if (inviteText.value.trim() && inviteText.value !== autoFilledInvite) return
  const detected = await lt.checkClipboardInvite()
  if (!detected || (inviteText.value.trim() && inviteText.value !== autoFilledInvite)) return
  inviteText.value = autoFilledInvite = detected.link
}

function formatRelativeTime(timestamp?: number | null) {
  if (!timestamp) return t('listen_together.not_available')

  const diff = Math.max(0, nowTick.value - timestamp)
  const minutes = Math.floor(diff / 60_000)
  const hours = Math.floor(diff / 3_600_000)
  const days = Math.floor(diff / 86_400_000)

  if (minutes < 1) return t('recent.just_now')
  if (hours < 1) return t('recent.minutes_ago', { count: minutes })
  if (days < 1) return t('recent.hours_ago', { count: hours })
  return t('recent.days_ago', { count: days })
}

// 组件常驻挂载, 剪贴板检测跟随弹窗打开时机
watch(() => props.open, (open) => {
  if (open) {
    if (lan.active) tab.value = 'lan'
    else if (cloudBusy.value) tab.value = 'cloud'
    nicknameDraft.value = lt.nickname
    void checkClipboard()
  }
})

function checkClipboardWhenOpen() {
  if (props.open) void checkClipboard()
}

onMounted(() => {
  void lan.init()
  nowTimer = setInterval(() => {
    nowTick.value = Date.now()
  }, 15_000)
  if (props.open) void checkClipboard()
  window.addEventListener('focus', checkClipboardWhenOpen)
  document.addEventListener('keydown', handleKeydown)
})

onUnmounted(() => {
  stageObserver?.disconnect()
  if (nowTimer) clearInterval(nowTimer)
  window.removeEventListener('focus', checkClipboardWhenOpen)
  document.removeEventListener('keydown', handleKeydown)
})
</script>

<template>
  <Teleport to="body">
    <Transition name="dialog">
      <div v-if="open" class="lt-overlay" @click="close">
        <div
          ref="panelRef"
          class="lt-dialog"
          role="dialog"
          aria-modal="true"
          :aria-label="t('listen_together.title')"
          tabindex="-1"
          @click.stop
          @keydown.tab="keepTabInside"
        >
    <header class="lt-header">
      <div class="lt-header-icon">
        <span class="material-symbols-rounded">speaker_group</span>
      </div>
      <div class="lt-header-text">
        <h3>{{ t('listen_together.title') }}</h3>
        <div class="lt-status">
          <template v-if="tab === 'cloud'">
            <span class="lt-status-dot" :style="{ background: statusColor }" />
            <span class="lt-status-text">{{ statusText }}</span>
            <span v-if="lt.isConnected" class="lt-role-badge" :class="lt.role || ''">
              {{ lt.isController ? t('listen_together.role_controller') : t('listen_together.role_listener') }}
            </span>
          </template>
          <template v-else>
            <span class="lt-status-dot" :style="{ background: lan.active ? 'var(--md-primary)' : 'var(--md-outline)' }" />
            <span class="lt-status-text">{{ lan.active ? t('lan.in_room') : t('lan.same_network') }}</span>
            <span v-if="lan.active" class="lt-role-badge" :class="{ controller: lan.isHost }">
              {{ lan.isHost ? t('lan.host') : t('lan.member') }}
            </span>
          </template>
        </div>
      </div>
      <button class="lt-close" :title="t('common.close')" :aria-label="t('common.close')" @click="close">
        <span class="material-symbols-rounded">close</span>
      </button>
    </header>

    <div class="lt-tabs" role="tablist" :aria-label="t('listen_together.title')" @keydown="handleTabKey">
      <span class="lt-tabs-indicator" :class="tab" aria-hidden="true" />
      <button
        role="tab"
        class="lt-tab"
        :class="{ selected: tab === 'cloud' }"
        :aria-selected="tab === 'cloud'"
        :tabindex="tab === 'cloud' ? 0 : -1"
        @click="selectTab('cloud')"
      >
        <span class="material-symbols-rounded">cloud</span>
        {{ t('lan.tab_cloud') }}
        <span v-if="cloudBusy" class="lt-tab-live" />
      </button>
      <button
        role="tab"
        class="lt-tab"
        :class="{ selected: tab === 'lan' }"
        :aria-selected="tab === 'lan'"
        :tabindex="tab === 'lan' ? 0 : -1"
        @click="selectTab('lan')"
      >
        <span class="material-symbols-rounded">wifi_tethering</span>
        {{ t('lan.tab_lan') }}
        <span v-if="lan.active" class="lt-tab-live" />
      </button>
    </div>

    <div class="lt-stage" :style="stageHeight === null ? undefined : { height: `${stageHeight}px` }">
    <div ref="stageInner" class="lt-stage-inner">
    <Transition :name="tabTransition" mode="out-in">
    <div v-if="tab === 'lan'" key="lan" class="lt-body">
      <div v-if="cloudBusy && !lan.active" class="lt-banner warning">
        <span class="material-symbols-rounded">block</span>
        <div class="lt-banner-content">
          <strong>{{ t('lan.cloud_active_title') }}</strong>
          <small>{{ t('lan.cloud_active_desc') }}</small>
        </div>
      </div>
      <Transition name="lan-fade" mode="out-in">
        <LanRoomView v-if="lan.active" key="room" />
        <LanLobby v-else-if="!cloudBusy" key="lobby" />
      </Transition>
    </div>

    <div v-else key="cloud" class="lt-cloud">
    <!-- 未连接状态 -->
    <div v-if="lan.active" class="lt-body">
      <div class="lt-banner warning">
        <span class="material-symbols-rounded">block</span>
        <div class="lt-banner-content">
          <strong>{{ t('lan.lan_active_title') }}</strong>
          <small>{{ t('lan.lan_active_desc') }}</small>
        </div>
      </div>
    </div>
    <div v-else-if="!lt.isConnected && lt.connectionState !== 'connecting' && !lt.roomId" class="lt-body">
      <div class="lt-field">
        <label for="lt-nickname">{{ t('listen_together.nickname') }}</label>
        <input
          id="lt-nickname"
          v-model="nicknameDraft"
          type="text"
          class="lt-input"
          :maxlength="LT_NICKNAME_MAX_LENGTH"
          :placeholder="t('listen_together.nickname_placeholder')"
          :aria-invalid="nicknameInvalid"
          :aria-describedby="nicknameInvalid ? 'lt-nickname-hint' : undefined"
        />
        <small v-if="nicknameInvalid" id="lt-nickname-hint" class="lt-field-hint error">
          {{ t('listen_together.invalid_nickname') }}
        </small>
      </div>

      <div class="lt-field">
        <label for="lt-invite">{{ t('listen_together.invite') }}</label>
        <textarea
          id="lt-invite"
          v-model="inviteText"
          class="lt-input lt-textarea"
          rows="3"
          spellcheck="false"
          :placeholder="t('listen_together.invite_placeholder')"
          :aria-invalid="inviteInvalid"
          aria-describedby="lt-invite-hint"
        />
        <small v-if="inviteInvalid" id="lt-invite-hint" class="lt-field-hint error">
          {{ t('listen_together.invite_invalid') }}
        </small>
        <small v-else-if="invite" id="lt-invite-hint" class="lt-field-hint ready">
          <span class="material-symbols-rounded">check_circle</span>
          {{ invite.inviter
            ? t('listen_together.invite_ready_from', { inviter: invite.inviter })
            : t('listen_together.invite_ready') }}
        </small>
      </div>

      <div class="lt-actions">
        <button class="lt-btn primary" :disabled="nicknameInvalid" @click="handleCreate">
          <span class="material-symbols-rounded">add</span>
          {{ t('listen_together.create_room') }}
        </button>
        <button class="lt-btn" :disabled="!invite || nicknameInvalid" @click="handleJoin">
          <span class="material-symbols-rounded">login</span>
          {{ t('listen_together.join_room') }}
        </button>
      </div>

      <div v-if="lt.sessionError" class="lt-error">{{ lt.sessionError }}</div>
    </div>

    <!-- 连接中；房间还在但通道断开时（等下一次重连）也停在这里 -->
    <div v-else-if="!lt.isConnected" class="lt-body lt-center">
      <span class="material-symbols-rounded spinning">progress_activity</span>
      <span>{{ lt.roomId ? t('listen_together.reconnecting') : t('listen_together.connecting') }}</span>
      <small class="lt-center-desc">
        {{ lt.roomId ? t('listen_together.reconnecting_desc') : t('listen_together.connecting_desc') }}
      </small>
      <!-- 重连可能一直连不上，房间还在就要能退出 -->
      <button v-if="lt.roomId" class="lt-btn danger lt-leave" @click="handleLeave">
        <span class="material-symbols-rounded">logout</span>
        {{ t('listen_together.leave_room') }}
      </button>
    </div>

    <!-- 已连接状态 -->
    <div v-else class="lt-body">
      <div class="lt-invite-card">
        <span class="material-symbols-rounded lt-invite-icon">group_add</span>
        <div class="lt-invite-text">
          <strong>{{ t('listen_together.invite_friends') }}</strong>
          <small>{{ t('listen_together.invite_hint') }}</small>
        </div>
        <button class="lt-btn primary compact" @click="lt.copyInviteLink()">
          <span class="material-symbols-rounded">content_copy</span>
          {{ t('listen_together.copy_invite') }}
        </button>
      </div>

      <div v-if="connectedBanner" class="lt-banner" :class="connectedBanner.tone">
        <span class="material-symbols-rounded">{{ connectedBanner.icon }}</span>
        <div class="lt-banner-content">
          <strong>{{ connectedBanner.title }}</strong>
          <small v-if="connectedBanner.desc">{{ connectedBanner.desc }}</small>
        </div>
      </div>

      <div class="lt-section">
        <h4>{{ t('listen_together.sync_status') }}</h4>
        <div class="lt-meta-grid">
          <div class="lt-meta-card">
            <span class="lt-meta-label">{{ t('listen_together.room_version') }}</span>
            <strong class="lt-meta-value">#{{ lt.roomState?.version ?? 0 }}</strong>
          </div>
          <div class="lt-meta-card">
            <span class="lt-meta-label">{{ t('listen_together.room_status') }}</span>
            <strong class="lt-status-chip" :class="roomStatusTone">{{ roomStatusText }}</strong>
          </div>
          <div class="lt-meta-card">
            <span class="lt-meta-label">{{ t('listen_together.recent_sync') }}</span>
            <strong class="lt-meta-value">{{ latestSyncLabel }}</strong>
            <small>{{ latestSyncTime }}</small>
          </div>
          <div class="lt-meta-card">
            <span class="lt-meta-label">{{ t('listen_together.last_room_update') }}</span>
            <strong class="lt-meta-value">{{ latestRoomUpdateTime }}</strong>
          </div>
          <div class="lt-meta-card">
            <span class="lt-meta-label">{{ t('listen_together.controller_heartbeat') }}</span>
            <strong class="lt-meta-value">{{ controllerHeartbeatTime }}</strong>
          </div>
        </div>
      </div>

      <!-- 成员列表 -->
      <div class="lt-section">
        <h4>{{ t('listen_together.members') }} ({{ lt.members.length }})</h4>
        <ul class="lt-member-list">
          <li v-for="m in lt.members" :key="m.userUuid" class="lt-member">
            <span class="material-symbols-rounded lt-member-icon">
              {{ m.role === 'controller' ? 'shield' : 'person' }}
            </span>
            <span class="lt-member-name">{{ m.nickname || m.userUuid.slice(0, 8) }}</span>
            <span class="lt-member-role">
              {{ m.role === 'controller' ? t('listen_together.role_controller') : t('listen_together.role_listener') }}
            </span>
          </li>
        </ul>
      </div>

      <!-- 房间设置（仅房主） -->
      <div v-if="lt.isController" class="lt-section">
        <h4>{{ t('listen_together.settings') }}</h4>
        <div class="lt-setting-list">
          <label v-for="option in roomSettingOptions" :key="option.key" class="lt-setting-row">
            <span class="lt-setting-text">
              <span class="lt-setting-title">{{ t(option.title) }}</span>
              <span class="lt-setting-desc">{{ t(option.desc) }}</span>
            </span>
            <span class="m3-switch">
              <input
                type="checkbox"
                :checked="lt.roomSettings[option.key]"
                @change="toggleRoomSetting(option.key, $event)"
              />
              <span class="track"><span class="thumb">
                <span v-if="lt.roomSettings[option.key]" class="material-symbols-rounded">check</span>
              </span></span>
            </span>
          </label>
        </div>
      </div>

      <button class="lt-btn danger lt-leave" @click="handleLeave">
        <span class="material-symbols-rounded">logout</span>
        {{ t('listen_together.leave_room') }}
      </button>
    </div>
    </div>
    </Transition>
    </div>
    </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped lang="scss">
.lt-overlay {
  position: fixed;
  inset: 0;
  z-index: 9000;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgb(0 0 0 / 0.32);
  -webkit-backdrop-filter: blur(6px) saturate(1.1);
  backdrop-filter: blur(6px) saturate(1.1);
}

.lt-dialog {
  --lt-dialog-max: min(84vh, 720px);
  --lt-stage-max: calc(var(--lt-dialog-max) - 132px);
  width: 420px;
  max-width: calc(100vw - 48px);
  max-height: var(--lt-dialog-max);
  background: var(--clean-dialog-surface);
  border-radius: var(--radius-xl);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  box-shadow: var(--shadow-3), 0 0 0 1px var(--hairline);
}

.lt-header {
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 22px 24px 14px;

  h3 {
    font-size: 17px;
    font-weight: 700;
    margin: 0;
    letter-spacing: -0.2px;
  }
}

.lt-header-icon {
  width: 44px;
  height: 44px;
  border-radius: 14px;
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--md-primary-container);
  color: var(--md-on-primary-container);

  .material-symbols-rounded { font-size: 24px; }
}

.lt-header-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.lt-status {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;

  .lt-role-badge { margin-left: 2px; }
}

.lt-status-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  transition: background var(--duration-short, 150ms);
}

.lt-status-text {
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
}

.lt-close {
  width: 34px;
  height: 34px;
  border-radius: var(--radius-full);
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--md-on-surface-variant);
  transition: background var(--duration-short, 150ms);
  &:hover { background: var(--md-surface-container-highest); }
  .material-symbols-rounded { font-size: 20px; }
}

.lt-tabs {
  position: relative;
  display: grid;
  grid-template-columns: 1fr 1fr;
  margin: 2px 24px 10px;
  padding: 4px;
  border-radius: var(--radius-full);
  background: var(--md-surface-container);
  flex-shrink: 0;
}

.lt-tabs-indicator {
  position: absolute;
  top: 4px;
  bottom: 4px;
  left: 4px;
  width: calc(50% - 4px);
  border-radius: var(--radius-full);
  background: var(--md-surface-container-highest);
  box-shadow: 0 1px 3px rgb(0 0 0 / 0.14), 0 0 0 1px var(--hairline);
  transition: transform var(--duration-medium) var(--ease-emphasized);

  &.lan { transform: translateX(100%); }
}

.lt-tab {
  position: relative;
  z-index: 1;
  height: 34px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  border-radius: var(--radius-full);
  font-size: var(--fs-13);
  font-weight: 600;
  color: var(--md-on-surface-variant);
  transition: color var(--duration-medium) var(--ease-standard);

  .material-symbols-rounded {
    font-size: 18px;
    transition: transform var(--duration-medium) var(--ease-emphasized);
  }

  &.selected {
    color: var(--md-on-surface);
    .material-symbols-rounded { transform: scale(1.08); color: var(--md-primary); }
  }

  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.lt-tab-live {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--md-primary);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--md-primary) 20%, transparent);
}

.lt-stage {
  flex: 0 1 auto;
  min-height: 0;
  overflow: hidden;
  transition: height var(--duration-medium) var(--ease-emphasized);
}

.lt-stage-inner {
  display: flex;
  flex-direction: column;
  max-height: var(--lt-stage-max);
}

.lt-cloud {
  display: flex;
  flex-direction: column;
  min-height: 0;
  max-height: var(--lt-stage-max);
}

.lt-pane-forward-enter-active,
.lt-pane-forward-leave-active,
.lt-pane-back-enter-active,
.lt-pane-back-leave-active {
  transition:
    opacity 160ms var(--ease-standard),
    transform var(--duration-medium) var(--ease-emphasized);
}

.lt-pane-forward-enter-from,
.lt-pane-back-leave-to { opacity: 0; transform: translateX(18px); }
.lt-pane-forward-leave-to,
.lt-pane-back-enter-from { opacity: 0; transform: translateX(-18px); }

.lt-body {
  flex: 1;
  min-height: 0;
  max-height: var(--lt-stage-max);
  overflow-y: auto;
  padding: 8px 24px 24px;
  display: flex;
  flex-direction: column;
  gap: 14px;

  // 内容超出时由 body 滚动，子项保持自身高度
  > * { flex-shrink: 0; }
}

.lt-center {
  align-items: center;
  justify-content: center;
  gap: 8px;
  color: var(--md-on-surface-variant);
}

.lt-center-desc {
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
}

.lt-textarea {
  height: auto;
  min-height: 72px;
  padding: 11px 16px;
  font-family: inherit;
  line-height: 1.45;
  resize: none;
  overflow-wrap: anywhere;
}

.lt-actions {
  display: flex;
  gap: 10px;
  margin-top: 4px;

  .lt-btn { flex: 1; }
}

.lt-error {
  font-size: var(--fs-12);
  color: var(--md-error);
  padding: 8px;
  background: var(--md-error-container);
  border-radius: 8px;
}

.lt-invite-card {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 12px 12px 12px 14px;
  border-radius: 16px;
  background: color-mix(in srgb, var(--md-primary-container) 72%, transparent);
  color: var(--md-on-primary-container);
}

.lt-invite-icon {
  font-size: 22px;
  flex-shrink: 0;
}

.lt-invite-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;

  strong { font-size: var(--fs-13); }

  small {
    font-size: var(--fs-11);
    line-height: 1.4;
    opacity: 0.8;
  }
}

.lt-role-badge {
  display: inline-block;
  font-size: var(--fs-11);
  font-weight: 500;
  padding: 2px 8px;
  border-radius: 10px;
  background: var(--md-secondary-container);
  color: var(--md-on-secondary-container);

  &.controller {
    background: var(--md-primary-container);
    color: var(--md-on-primary-container);
  }
}

.lt-banner {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 10px 12px;
  border-radius: 12px;

  .material-symbols-rounded {
    font-size: 18px;
    margin-top: 1px;
  }

  &.warning {
    background: color-mix(in srgb, var(--md-tertiary-container) 88%, transparent);
    color: var(--md-on-tertiary-container);
  }

  &.success {
    background: color-mix(in srgb, var(--md-primary-container) 88%, transparent);
    color: var(--md-on-primary-container);
  }
}

.lt-banner-content {
  display: flex;
  flex-direction: column;
  gap: 2px;

  strong {
    font-size: var(--fs-13);
  }

  small {
    font-size: var(--fs-11);
    opacity: 0.8;
  }
}

.lt-meta-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}

.lt-meta-card {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 10px 12px;
  border-radius: 12px;
  background: var(--md-surface-container-low);
  border: 1px solid var(--hairline);

  // 奇数张时最后一张占满一行，避免右侧留空
  &:last-child:nth-child(odd) { grid-column: 1 / -1; }

  small {
    font-size: var(--fs-11);
    color: var(--md-on-surface-variant);
  }
}

.lt-meta-label {
  font-size: var(--fs-11);
  color: var(--md-on-surface-variant);
}

.lt-meta-value {
  font-size: var(--fs-13);
  font-weight: 600;
}

.lt-status-chip {
  display: inline-flex;
  align-items: center;
  width: fit-content;
  padding: 3px 8px;
  border-radius: 999px;
  font-size: var(--fs-11);
  font-weight: 600;

  &.success {
    background: var(--md-primary-container);
    color: var(--md-on-primary-container);
  }

  &.warning {
    background: var(--md-tertiary-container);
    color: var(--md-on-tertiary-container);
  }

  &.danger {
    background: var(--md-error-container);
    color: var(--md-on-error-container);
  }
}

.lt-member-list {
  list-style: none;
  padding: 0;
  margin: 0;
}

.lt-member {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 0;
  font-size: var(--fs-13);
}

.lt-member-icon {
  font-size: 18px;
  color: var(--md-on-surface-variant);
}

.lt-member-name {
  flex: 1;
}

.lt-member-role {
  font-size: var(--fs-11);
  color: var(--md-on-surface-variant);
}

// 过渡动画（对齐 AddToPlaylistDialog 的房屋风格）
.dialog-enter-active {
  transition: opacity 200ms ease-out;
  .lt-dialog { transition: transform 300ms cubic-bezier(0.05, 0.7, 0.1, 1), opacity 200ms; }
}
.dialog-leave-active {
  transition: opacity 150ms ease-in;
  .lt-dialog { transition: transform 200ms cubic-bezier(0.3, 0, 0.8, 0.15), opacity 150ms; }
}
.dialog-enter-from {
  opacity: 0;
  .lt-dialog { transform: scale(0.85); opacity: 0; }
}
.dialog-leave-to {
  opacity: 0;
  .lt-dialog { transform: scale(0.92); opacity: 0; }
}

@media (prefers-reduced-motion: reduce) {
  .lt-stage,
  .lt-tabs-indicator { transition: none; }
  .lt-pane-forward-enter-active,
  .lt-pane-forward-leave-active,
  .lt-pane-back-enter-active,
  .lt-pane-back-leave-active { transition: opacity 80ms linear; transform: none; }
}

@media (prefers-reduced-motion: reduce) {
  .dialog-enter-active,
  .dialog-leave-active,
  .dialog-enter-active .lt-dialog,
  .dialog-leave-active .lt-dialog { transition: none; }
}
</style>

<!-- 输入框、按钮、开关等基础样式由云端与局域网两个页签共用 -->
<style lang="scss">
.lt-dialog {
  .lt-field {
    display: flex;
    flex-direction: column;
    gap: 6px;

    label {
      font-size: var(--fs-12);
      font-weight: 600;
      color: var(--md-on-surface-variant);
      margin-left: 4px;
    }
  }

  .lt-input {
    height: 46px;
    padding: 0 16px;
    border-radius: 14px;
    border: 1.5px solid transparent;
    background: var(--md-surface-container);
    color: var(--md-on-surface);
    font-size: var(--fs-14);
    outline: none;
    transition: border-color 160ms, background 160ms;

    &::placeholder { color: var(--md-on-surface-variant); opacity: 0.55; }
    &:hover { background: var(--md-surface-container-highest); }
    &:focus {
      border-color: var(--md-primary);
      background: var(--md-surface-container-low);
    }
    &[aria-invalid='true'] { border-color: var(--md-error); }
  }

  .lt-field-hint {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-left: 4px;
    font-size: var(--fs-12);
    color: var(--md-on-surface-variant);

    .material-symbols-rounded { font-size: var(--fs-15); }
    &.ready { color: var(--md-primary); }
    &.error { color: var(--md-error); }
  }

  .lt-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    height: 40px;
    padding: 0 16px;
    border-radius: var(--radius-full);
    font-size: var(--fs-14);
    font-weight: 600;
    background: var(--md-surface-container-high);
    color: var(--md-on-surface);
    transition: background 150ms, filter 150ms, transform 120ms var(--easing-emphasized, cubic-bezier(0.2, 0, 0, 1));

    .material-symbols-rounded { font-size: 19px; }

    &:hover { filter: brightness(1.05); }
    &:active { transform: scale(0.97); }
    &:disabled { opacity: 0.4; pointer-events: none; }

    &.primary {
      background: var(--md-primary);
      color: var(--md-on-primary);
      &:hover { filter: brightness(1.06); }
    }

    &.danger {
      background: var(--md-error-container);
      color: var(--md-on-error-container);
      &:hover { filter: brightness(1.04); }
    }

    &.compact {
      flex-shrink: 0;
      height: 36px;
      padding: 0 14px;
      font-size: var(--fs-13);

      .material-symbols-rounded { font-size: 17px; }
    }
  }

  .lt-leave { margin-top: 2px; }

  .lt-section {
    h4 {
      font-size: var(--fs-13);
      font-weight: 600;
      margin: 0 0 6px;
    }
  }

  .lt-setting-list {
    display: flex;
    flex-direction: column;
    border-radius: 12px;
    background: var(--md-surface-container-low);
    border: 1px solid var(--hairline);
    overflow: hidden;
  }

  .lt-setting-row {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 12px;
    cursor: pointer;
    transition: background var(--duration-short, 150ms);

    & + & { border-top: 1px solid var(--hairline); }
    &:hover { background: var(--md-surface-container); }
  }

  .lt-setting-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .lt-setting-title {
    font-size: var(--fs-13);
    font-weight: 600;
  }

  .lt-setting-desc {
    font-size: var(--fs-11);
    line-height: 1.4;
    color: var(--md-on-surface-variant);
  }

  .spinning {
    animation: lt-spin 1s linear infinite;
  }

  @keyframes lt-spin { to { transform: rotate(360deg); } }
}
</style>
<style lang="scss" src="./listen-together/lanShared.scss"></style>
