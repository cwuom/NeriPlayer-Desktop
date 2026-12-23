<script setup lang="ts">
import { ref } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { serverErrorMessageKey } from '@/modules/server/errors'
import type { ServerProfile } from '@/modules/server/types'
import { useServerStore } from '@/stores/server'
import { useToastStore } from '@/stores/toast'
import ServerAccountDialog from './ServerAccountDialog.vue'

const { t } = useI18n()
const servers = useServerStore()
const toast = useToastStore()
void servers.ensureLoaded()

const showEditor = ref(false)
const editing = ref<ServerProfile | null>(null)
const showRemove = ref(false)
const removing = ref<ServerProfile | null>(null)

function edit(profile: ServerProfile | null) {
  editing.value = profile
  showEditor.value = true
}

function askRemove(profile: ServerProfile) {
  removing.value = profile
  showRemove.value = true
}

async function confirmRemove() {
  const profile = removing.value
  showRemove.value = false
  if (!profile) return
  try {
    await servers.remove(profile)
    toast.success(t('server.removed', { name: profile.label }))
  } catch (error) {
    toast.error(t(serverErrorMessageKey(error)))
  }
}
</script>

<template>
  <div class="section-label">{{ t('server.title') }}</div>
  <div v-for="profile in servers.profiles" :key="profile.id" class="setting-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">dns</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ profile.label }}</div>
      <div class="setting-desc server-address">{{ profile.username }} · {{ profile.baseUrl }}</div>
    </div>
    <button type="button" class="server-row-btn" :title="t('server.edit')" :aria-label="t('server.edit')" @click="edit(profile)">
      <span class="material-symbols-rounded">edit</span>
    </button>
    <button type="button" class="server-row-btn danger" :title="t('server.remove')" :aria-label="t('server.remove')" @click="askRemove(profile)">
      <span class="material-symbols-rounded">delete</span>
    </button>
  </div>
  <div class="setting-card">
    <div class="setting-icon-wrap"><span class="material-symbols-rounded">add_link</span></div>
    <div class="setting-info">
      <div class="setting-title">{{ t('server.add') }}</div>
      <div v-if="servers.loadError" class="setting-desc server-load-error" role="alert">{{ t(serverErrorMessageKey(servers.loadError)) }}</div>
      <div v-else class="setting-desc">{{ t('server.settings_desc') }}</div>
    </div>
    <button v-if="servers.loadError" type="button" class="server-add-btn" @click="servers.ensureLoaded()">{{ t('player.retry') }}</button>
    <button v-else type="button" class="server-add-btn" :disabled="!servers.loaded" @click="edit(null)">{{ t('server.add_action') }}</button>
  </div>

  <ServerAccountDialog v-model:open="showEditor" :profile="editing" />
  <M3Dialog
    v-model:open="showRemove"
    icon="delete"
    :title="t('server.remove_title')"
    :confirm-text="t('server.remove')"
    confirm-danger
    @confirm="confirmRemove"
  >
    <p class="server-remove-text">{{ t('server.remove_warning', { name: removing?.label ?? '' }) }}</p>
  </M3Dialog>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;

@include primitives.card-body;

@include primitives.card-text;

/* 卡片行距与下面的播放记录同步保持一致 */
.section-label { margin-top: 28px; }

.server-address { overflow-wrap: anywhere; }
.server-load-error { color: var(--md-error); }

.server-row-btn {
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  width: 34px;
  height: 34px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: transparent;
  color: var(--md-on-surface-variant);
  cursor: pointer;
  transition: background var(--duration-short), color var(--duration-short);

  .material-symbols-rounded { font-size: 20px; }
  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  &.danger:hover { color: var(--md-error); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 1px; }
}

.server-row-btn + .server-row-btn { margin-left: -10px; }

.server-add-btn {
  flex-shrink: 0;
  min-height: 34px;
  padding: 0 18px;
  border: 0;
  border-radius: var(--radius-full);
  background: var(--md-primary);
  color: var(--md-on-primary);
  font-family: inherit;
  font-size: var(--fs-13);
  font-weight: 600;
  cursor: pointer;
  transition: filter var(--duration-short);

  &:hover:not(:disabled) { filter: brightness(1.06); }
  &:disabled { opacity: 0.45; cursor: default; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
}

.server-remove-text {
  margin: 0;
  font-size: var(--fs-14);
  line-height: 1.6;
  color: var(--md-on-surface-variant);
}
</style>
