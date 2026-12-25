<script setup lang="ts">
// 只读地看一眼主脚本，和包里有哪些文件
import { ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { sourceOfMod } from '@/modules/mods/api'
import { failureText } from '@/modules/mods/manage/failureText'
import type { InstalledMod } from '@/modules/mods/types'
import { modText } from '@/stores/mods/manage'

const open = defineModel<boolean>({ required: true })
const props = defineProps<{ mod: InstalledMod }>()
const { t } = useI18n()
const source = ref('')
const failure = ref('')

watch(open, async (shown) => {
  if (!shown) return
  failure.value = ''
  try {
    source.value = await sourceOfMod(props.mod.manifest.id)
  } catch (error) {
    source.value = ''
    failure.value = modText(failureText(error, 'mods.source_failed'))
  }
})
</script>

<template>
  <M3Dialog v-model:open="open" :title="mod.manifest.name" icon="code">
    <div class="mod-source mod-wide-dialog">
      <details v-if="mod.files.length">
        <summary>{{ t('mods.files_count', [mod.files.length]) }}</summary>
        <ul><li v-for="file in mod.files" :key="file">{{ file }}</li></ul>
      </details>
      <p v-if="failure" role="alert">{{ failure }}</p>
      <pre v-else tabindex="0">{{ source }}</pre>
    </div>
    <template #actions="{ close }">
      <button type="button" class="m3-btn filled" @click="close">{{ t('common.close') }}</button>
    </template>
  </M3Dialog>
</template>

<style scoped>
.mod-source { white-space: normal; font-size: var(--fs-12); }
.mod-source summary { cursor: pointer; }
.mod-source ul { margin: 6px 0 12px; padding-left: 18px; font-family: var(--font-mono); overflow-wrap: anywhere; }
.mod-source p { margin: 0; color: var(--md-error); }

.mod-source pre {
  margin: 10px 0 0;
  padding: 12px;
  border-radius: var(--radius-md);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface);
  font-family: var(--font-mono);
  font-size: var(--fs-11);
  line-height: 1.6;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
</style>
