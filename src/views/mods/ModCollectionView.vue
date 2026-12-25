<script setup lang="ts">
// 模组音源里的歌单、专辑、歌手和分区：/mod/:modId/:kind/:id，打开时已经知道的内容在 history.state.subject 里
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRoute, useRouter } from 'vue-router'
import ModArtistDetail from '@/components/mods/source/ModArtistDetail.vue'
import ModSectionDetail from '@/components/mods/source/ModSectionDetail.vue'
import ModSongCollection from '@/components/mods/source/ModSongCollection.vue'
import { useModsStore } from '@/stores/mods'
import { readOpened } from '@/stores/mods/listings'

defineOptions({ name: 'ModCollectionView' })

const { t } = useI18n()
const route = useRoute()
const router = useRouter()
const mods = useModsStore()

// 换了地址就是新的一页，离开时的过渡动画里不能跟着变
const [modId, kind, id] = [route.params.modId, route.params.kind, route.params.id].map(String)
const subject: unknown = (window.history.state as { subject?: unknown } | null)?.subject
const mod = computed(() => {
  const found = mods.find(modId)
  return found?.running ? found : null
})
const opened = computed(() => (mod.value ? readOpened(mod.value, kind, id, subject) : null))
</script>

<template>
  <!-- 每一支都只有一个根元素，切换页面的过渡动画才能正常结束 -->
  <ModSongCollection v-if="mod && opened?.kind === 'playlist'" :mod="mod" :opened="{ playlist: opened.value }" />
  <ModSongCollection v-else-if="mod && opened?.kind === 'album'" :mod="mod" :opened="{ album: opened.value }" />
  <ModArtistDetail v-else-if="mod && opened?.kind === 'artist'" :mod="mod" :opened="opened.value" />
  <ModSectionDetail v-else-if="mod && opened?.kind === 'section'" :mod="mod" :opened="opened.value" />
  <div v-else class="detail-view">
    <header class="detail-header" data-tauri-drag-region>
      <button type="button" class="back-btn" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
    </header>
    <div class="state-center" role="status">
      <span v-if="!mods.ready" class="material-symbols-rounded spinning">progress_activity</span>
      <template v-else>
        <span class="material-symbols-rounded mod-gone">extension_off</span>
        <p>{{ t('mods.failure_stopped') }}</p>
      </template>
    </div>
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.mod-gone { font-size: 48px; opacity: 0.3; }
</style>
