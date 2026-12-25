<script setup lang="ts">
// 设置里的“模组”：平时是列表，点开一个就换成它的详情。`?mod=<标识>` 直接打开详情
import { computed, nextTick, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRoute, useRouter } from 'vue-router'
import { LX_HOST } from '@/modules/mods/manage/overview'
import type { ModDrop } from '@/modules/mods/manage/fileDrop'
import { useModsStore } from '@/stores/mods'
import { useModManageStore } from '@/stores/mods/manage'
import { useToastStore } from '@/stores/toast'
import ModDetail from './ModDetail.vue'
import ModInstallDialog from './ModInstallDialog.vue'
import ModList from './ModList.vue'
import ModOriginDialog from './ModOriginDialog.vue'
import { useModFileDrop } from './useModFileDrop'

const { t } = useI18n()
const route = useRoute()
const router = useRouter()
const mods = useModsStore()
const manage = useModManageStore()
const toast = useToastStore()

const rootRef = ref<HTMLElement>()
const origin = ref<{ type: 'url' | 'text', value: string } | null>(null)
const opened = computed(() => (manage.openedId ? mods.find(manage.openedId) : null))

const dropping = useModFileDrop(() => !manage.busy && !manage.preview && !origin.value, ({ path }: ModDrop) => {
  if (path) void manage.openPath(path)
  else toast.error(t('mods.drop_unsupported'))
})

watch(() => route.query.mod, (id) => {
  if (typeof id !== 'string' || !id) return
  manage.openedId = id
  const { mod: _applied, ...query } = route.query
  void router.replace({ query })
}, { immediate: true })

const scroller = () => rootRef.value?.closest<HTMLElement>('.settings-content-scroll') ?? null
let listTop = 0
watch(() => opened.value?.manifest.id ?? null, async (id, before) => {
  const container = scroller()
  if (!container) return
  if (!before) listTop = container.scrollTop
  await nextTick()
  container.scrollTop = id ? 0 : listTop
}, { flush: 'pre' })

/** 洛雪脚本是从“洛雪音源”里点进来的，回到那里 */
function back() {
  const fromHost = opened.value?.manifest.kind === 'lx' && mods.find(LX_HOST)
  manage.openedId = fromHost ? LX_HOST : null
}

const askLink = (value = '') => { origin.value = { type: 'url', value } }
const askText = () => { origin.value = { type: 'text', value: '' } }
</script>

<template>
  <div ref="rootRef" class="mod-settings">
    <ModDetail v-if="opened" :key="opened.manifest.id" :mod="opened" @back="back" @link="askLink" />
    <ModList v-else @link="askLink()" @paste="askText" />
    <ModOriginDialog v-model="origin" />
    <ModInstallDialog />
    <Teleport to="body">
      <div v-if="dropping" class="mod-drop" aria-hidden="true">
        <span class="material-symbols-rounded">upload_file</span>
        {{ t('mods.drop_hint') }}
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.mod-drop {
  position: fixed;
  top: 0;
  right: 0;
  bottom: 0;
  left: 0;
  z-index: 8900;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  background: color-mix(in srgb, var(--md-surface) 86%, transparent);
  color: var(--md-primary);
  font-size: 18px;
  font-weight: 600;
  pointer-events: none;
}

.mod-drop .material-symbols-rounded { margin-bottom: 12px; font-size: 48px; }
</style>
