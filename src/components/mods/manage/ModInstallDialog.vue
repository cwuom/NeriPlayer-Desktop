<script setup lang="ts">
// 安装和更新前的确认：它是谁写的、要哪些权限、访问哪些网站。没有点确认以前脚本不会运行
import { computed, ref, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { modByline } from '@/modules/mods/manage/looks'
import { defaultGrants } from '@/modules/mods/manage/permissions'
import type { ModPermissionId, ModPreview } from '@/modules/mods/types'
import { useModManageStore } from '@/stores/mods/manage'
import { formatStorageSize } from '@/utils/storage'
import ModAvatar from './ModAvatar.vue'
import ModPermissionRows from './ModPermissionRows.vue'

const { t } = useI18n()
const manage = useModManageStore()

/** 关窗口的动画里还看得到内容 */
const shown = shallowRef<ModPreview | null>(null)
const granted = ref<string[]>([])
const updating = computed(() => shown.value?.installedVersion != null)

watch(() => manage.preview, (preview) => {
  if (!preview) return
  shown.value = preview
  granted.value = defaultGrants(preview)
}, { immediate: true })

function apply(id: ModPermissionId, on: boolean): Promise<boolean> {
  granted.value = on ? [...granted.value, id] : granted.value.filter(other => other !== id)
  return Promise.resolve(true)
}
</script>

<template>
  <M3Dialog
    :open="!!manage.preview"
    :title="updating ? t('mods.action_update') : t('mods.action_install')"
    icon="extension"
    :confirm-text="updating ? t('mods.action_update') : t('mods.action_install')"
    :confirm-disabled="manage.busy"
    :busy="manage.busy"
    @cancel="manage.cancelInstall()"
    @confirm="manage.install(granted)"
  >
    <div v-if="shown" class="mod-install">
      <div class="who">
        <ModAvatar :manifest="shown.manifest" :size="48" />
        <div>
          <strong>{{ shown.manifest.name }}</strong>
          <span>{{ modByline(shown.manifest, t('mods.kind_lx')) }}</span>
          <span v-if="updating">{{ t('mods.update_from', [shown.installedVersion, shown.manifest.version]) }}</span>
          <span class="id">{{ shown.manifest.id }}</span>
        </div>
      </div>
      <p v-if="shown.manifest.description">{{ shown.manifest.description }}</p>
      <p class="notice">{{ shown.manifest.kind === 'lx' ? t('mods.confirm_lx') : t('mods.confirm_notice') }}</p>
      <p v-if="updating && shown.newHosts.length" class="notice warning">{{ t('mods.new_hosts', [shown.newHosts.join(', ')]) }}</p>
      <p v-if="updating" class="notice">{{ t('mods.update_kept') }}</p>

      <ModPermissionRows
        :manifest="shown.manifest"
        :hosts="shown.manifest.networkHosts"
        :granted="granted"
        :added="updating ? shown.newPermissions : []"
        :only-added="updating"
        :apply="apply"
      />

      <details v-if="shown.files.length" class="files">
        <summary>{{ t('mods.files_count', [shown.files.length]) }} · {{ formatStorageSize(shown.sizeBytes) }}</summary>
        <ul><li v-for="file in shown.files" :key="file">{{ file }}</li></ul>
      </details>
      <p v-if="shown.skipped.length" class="notice warning">{{ t('mods.skipped_files', [shown.skipped.join(', ')]) }}</p>
    </div>
  </M3Dialog>
</template>

<style scoped lang="scss">
.mod-install {
  /* 卡片的描边画在外沿，留出来才不会被窗口裁掉 */
  padding: 1px;
  white-space: normal;
  overflow-wrap: anywhere;

  p { margin: 12px 0 0; }
}

.who {
  display: flex;
  align-items: center;

  > div {
    display: flex;
    flex-direction: column;
    min-width: 0;
    margin-left: 14px;
  }

  strong { color: var(--md-on-surface); font-size: var(--fs-15); }
  span { font-size: var(--fs-12); line-height: 1.5; }
  .id { font-family: var(--font-mono); font-size: var(--fs-11); }
}

.mod-install .notice {
  padding: 10px 12px;
  border-radius: var(--radius-md);
  background: var(--md-surface-container-high);
  font-size: var(--fs-12);
  line-height: 1.5;

  &.warning { background: color-mix(in srgb, var(--md-error) 12%, transparent); color: var(--md-error); }
}

.files {
  margin-top: 16px;
  font-size: var(--fs-12);

  summary { cursor: pointer; }
  ul { max-height: 160px; margin: 8px 0 0; padding: 0 0 0 18px; overflow: auto; font-family: var(--font-mono); }
}
</style>
