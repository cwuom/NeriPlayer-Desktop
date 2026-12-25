<script setup lang="ts">
// 模组申请的权限，分成“需要留意”和“一般权限”。安装确认页和详情页共用
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import {
  isPhoneOnly, permissionAbout, permissionGroups, permissionLook, reachesAnyHost, requestedPermissions,
} from '@/modules/mods/manage/permissions'
import type { ModManifest, ModPermissionId } from '@/modules/mods/types'
import ModCard from './ModCard.vue'
import ModSectionTitle from './ModSectionTitle.vue'
import ModSwitch from './ModSwitch.vue'
import ModTag from './ModTag.vue'

const props = defineProps<{
  manifest: ModManifest
  /** 清单里写的，加上用户登录时亲手填的 */
  hosts: string[]
  granted: string[]
  /** 更新时新增的，标出来 */
  added?: string[]
  /** 更新时只能决定新增的那些 */
  onlyAdded?: boolean
  apply: (id: ModPermissionId, on: boolean) => Promise<boolean>
}>()
const { t } = useI18n()

const groups = computed(() => {
  const { risky, ordinary } = permissionGroups(props.manifest)
  return [
    { title: t('mods.permissions_risky'), ids: risky, warning: true },
    { title: t('mods.permissions_ordinary'), ids: ordinary, warning: false },
  ].filter(group => group.ids.length)
})
const isNew = (id: ModPermissionId) => !!props.added?.includes(id)
const shownHosts = (id: ModPermissionId) => (id === 'network' && !reachesAnyHost(props.hosts) ? props.hosts : [])
</script>

<template>
  <ModSectionTitle v-if="!requestedPermissions(manifest).length" :title="t('mods.permissions_title')" :note="t('mods.permissions_none')" />
  <template v-for="group in groups" :key="group.title">
    <ModSectionTitle :title="group.title" />
    <ModCard
      v-for="id in group.ids"
      :key="id"
      :title="t(permissionLook(id).title)"
      :desc="t(permissionAbout(id, hosts))"
      :icon="permissionLook(id).icon"
      :warning="group.warning"
    >
      <div v-if="isNew(id) || isPhoneOnly(id) || id === 'network' && hosts.length" class="mod-permission-tags">
        <ModTag v-if="isNew(id)" warning>{{ t('mods.permission_new') }}</ModTag>
        <ModTag v-if="isPhoneOnly(id)">{{ t('mods.permission_phone_only') }}</ModTag>
        <ModTag v-if="id === 'network' && reachesAnyHost(hosts)" warning>{{ t('mods.hosts_any') }}</ModTag>
        <ModTag v-for="host in shownHosts(id)" :key="host">{{ host }}</ModTag>
      </div>
      <template #trailing>
        <ModSwitch
          :checked="granted.includes(id)"
          :label="t(permissionLook(id).title)"
          :disabled="onlyAdded && !isNew(id)"
          :apply="on => apply(id, on)"
        />
      </template>
    </ModCard>
  </template>
</template>

<style scoped>
.mod-permission-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 6px;
  margin-top: 6px;
}
</style>
