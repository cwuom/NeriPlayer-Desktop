<script setup lang="ts">
// 模组音源的账号：是谁、会员到什么时候、登录和退出
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import ModAvatar from '@/components/mods/manage/ModAvatar.vue'
import ModButton from '@/components/mods/manage/ModButton.vue'
import ModCard from '@/components/mods/manage/ModCard.vue'
import ModTag from '@/components/mods/manage/ModTag.vue'
import { accountText, shownBadge } from '@/modules/mods/manage/login'
import { modPicture } from '@/modules/mods/network'
import type { InstalledMod } from '@/modules/mods/types'
import { modText, useModManageStore } from '@/stores/mods/manage'

const props = defineProps<{ mod: InstalledMod }>()
const { t } = useI18n()
const manage = useModManageStore()

const source = computed(() => props.mod.contributions.source)
const id = computed(() => props.mod.manifest.id)
const signedIn = computed(() => props.mod.accountName !== null)
const card = computed(() => props.mod.accountCard)
const badge = computed(() => shownBadge(card.value, Date.now()))
const until = computed(() =>
  (badge.value && card.value.expiresAt ? t('mods.account_until', [new Date(card.value.expiresAt).toLocaleDateString()]) : ''))
const usable = computed(() => props.mod.running && props.mod.allowed.includes('account'))
</script>

<template>
  <ModCard :title="source?.name || mod.manifest.name" :desc="modText(accountText(mod))">
    <template #icon>
      <BilibiliCoverImage v-if="signedIn && card.avatarUrl" :src="modPicture(mod, card.avatarUrl)" class="mod-face">
        <ModAvatar :manifest="mod.manifest" :icon="source?.icon" :size="36" />
      </BilibiliCoverImage>
      <ModAvatar v-else :manifest="mod.manifest" :icon="source?.icon" :size="36" />
    </template>
    <div v-if="signedIn && (card.detail || badge)" class="mod-account-below">
      <span v-if="card.detail">{{ card.detail }}</span>
      <ModTag v-if="badge">{{ badge }}</ModTag>
      <span v-if="until">{{ until }}</span>
    </div>
    <template #trailing>
      <ModButton v-if="!signedIn" strong :disabled="!usable" @click="manage.signIn(id)">{{ t('mods.login') }}</ModButton>
      <template v-else>
        <ModButton v-if="mod.accountExpired" strong :disabled="!usable" @click="manage.signIn(id)">{{ t('mods.login_again') }}</ModButton>
        <ModButton danger @click="manage.logout(id)">{{ t('mods.logout') }}</ModButton>
      </template>
    </template>
  </ModCard>
</template>

<style scoped>
.mod-face { width: 36px; height: 36px; border-radius: 50%; object-fit: cover; }

.mod-account-below {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
  margin-top: 5px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-11);
}
</style>
