<script setup lang="ts">
// 应用自己问用户要不要给模组一项权限。盾牌和“这是 NeriPlayer 在询问”只有应用能画，
// 模组写的话单独放在一个框里
import { computed, onBeforeUnmount, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ModAvatar from '@/components/mods/manage/ModAvatar.vue'
import ModButton from '@/components/mods/manage/ModButton.vue'
import ModTag from '@/components/mods/manage/ModTag.vue'
import { CONSENT_READY_MS, type ConsentAnswer, type ConsentQuestion } from '@/modules/mods/dialog/consent'
import type { DeskEntry } from '@/modules/mods/dialog/desk'
import { permissionAbout, permissionLook, permissionRisk, reachesAnyHost } from '@/modules/mods/manage/permissions'
import ModDialogFrame from './ModDialogFrame.vue'

const props = defineProps<{ entry: DeskEntry<ConsentQuestion> }>()
const { t } = useI18n()
const { mod, wish, reason, canMute } = props.entry.content

const ready = ref(false)
const timer = setTimeout(() => { ready.value = true }, CONSENT_READY_MS)
onBeforeUnmount(() => clearTimeout(timer))

const hosts = [...mod.manifest.networkHosts, ...mod.serverHosts]
const asked = computed(() => (wish.permission ? {
  look: permissionLook(wish.permission), about: t(permissionAbout(wish.permission, hosts)),
  risky: permissionRisk(mod.manifest, wish.permission) === 'high', hosts: wish.permission === 'network' && !reachesAnyHost(hosts) ? hosts : [],
} : null))

function answer(value: ConsentAnswer) {
  if (value === 'deny' || ready.value) props.entry.reply(value)
}
</script>

<template>
  <ModDialogFrame :title="t(wish.permission ? 'mods.consent_title' : 'mods.consent_title_option', [mod.manifest.name])" @close="answer('deny')">
    <template #icon><ModAvatar :manifest="mod.manifest" :size="40" /></template>
    <p class="seal"><span class="material-symbols-rounded" aria-hidden="true">verified_user</span>{{ t('mods.consent_by_app') }}</p>
    <div v-if="asked" class="wish" :class="{ risky: asked.risky }">
      <span class="material-symbols-rounded" aria-hidden="true">{{ asked.look.icon }}</span>
      <div class="words">
        <strong>{{ t(asked.look.title) }}</strong>
        <p>{{ asked.about }}</p>
        <div v-if="asked.risky || asked.hosts.length" class="tags">
          <ModTag v-if="asked.risky" warning>{{ t('mods.permissions_risky') }}</ModTag>
          <ModTag v-for="host in asked.hosts" :key="host">{{ host }}</ModTag>
        </div>
      </div>
    </div>
    <div v-else class="quoted">
      <span class="label">{{ t('mods.consent_option') }}</span>
      <strong>{{ wish.title }}</strong>
      <p v-if="wish.description">{{ wish.description }}</p>
    </div>
    <div v-if="reason" class="quoted">
      <span class="label">{{ t('mods.consent_reason') }}</span>
      <p>{{ reason }}</p>
    </div>
    <p class="note">{{ t(canMute ? 'mods.consent_never_note' : 'mods.consent_later') }}</p>
    <template #actions>
      <ModButton v-if="canMute" class="never" :disabled="!ready" @click="answer('never')">{{ t('mods.consent_never') }}</ModButton>
      <ModButton @click="answer('deny')">{{ t('mods.consent_refuse') }}</ModButton>
      <ModButton strong :disabled="!ready" @click="answer('allow')">{{ t('mods.consent_agree') }}</ModButton>
    </template>
  </ModDialogFrame>
</template>

<style scoped lang="scss">
p { margin: 0; overflow-wrap: anywhere; }
strong { color: var(--md-on-surface); font-weight: 650; overflow-wrap: anywhere; }

.seal {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-bottom: 12px;
  color: var(--md-primary);
  font-size: var(--fs-13);
  font-weight: 600;
  .material-symbols-rounded { font-size: 18px; }
}

.wish {
  display: flex;
  gap: 12px;
  padding: 14px 16px;
  border-radius: var(--radius-lg);
  background: var(--page-card);
  font-size: var(--fs-13);

  > .material-symbols-rounded { flex-shrink: 0; color: var(--md-primary); font-size: 22px; }
  &.risky > .material-symbols-rounded { color: var(--md-error); }
}

.words { min-width: 0; }
.tags { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; }

.quoted {
  margin-top: 10px;
  padding: 10px 14px;
  border-radius: var(--radius-lg);
  box-shadow: inset 0 0 0 1px var(--md-outline-variant);
  font-size: var(--fs-13);
  white-space: pre-line;
}

.label { display: block; margin-bottom: 2px; font-size: var(--fs-11); font-weight: 600; opacity: 0.8; }
.note { margin-top: 12px; font-size: var(--fs-12); }
.never { margin-right: auto; }
</style>
