<script setup lang="ts">
// 应用替用户停用了出错的模组时告诉他一声，同一次只说一遍
import { computed, ref, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { useModManageStore } from '@/stores/mods/manage'

const { t } = useI18n()
const manage = useModManageStore()

const open = ref(false)
const names = shallowRef<string[]>([])
const title = computed(() => (names.value.length === 1 ? t('mods.halt_title', names.value) : t('mods.halt_title_many')))

/** 已经给用户看过、后端还没来得及记下的 */
let told = new Set<string>()

watch(() => manage.halted, (halted) => {
  const fresh = halted.filter(mod => !told.has(mod.manifest.id))
  told = new Set(halted.map(mod => mod.manifest.id))
  if (!fresh.length) return
  names.value = open.value ? halted.map(mod => mod.manifest.name) : fresh.map(mod => mod.manifest.name)
  open.value = true
}, { immediate: true })

/** 用户自己关掉的才算看过 */
function close() {
  open.value = false
  void manage.haltsSeen()
}
</script>

<template>
  <M3Dialog :open="open" :title="title" icon="extension_off" @update:open="close" @confirm="close">
    <div class="mod-halt">
      <ul v-if="names.length > 1"><li v-for="name in names" :key="name">{{ name }}</li></ul>
      <p>{{ t('mods.halt_faulty') }}</p>
      <p>{{ t('mods.halt_kept') }}</p>
    </div>
    <template #actions>
      <button type="button" class="m3-btn filled" @click="close">{{ t('mods.halt_close') }}</button>
    </template>
  </M3Dialog>
</template>

<style scoped>
.mod-halt { white-space: normal; overflow-wrap: anywhere; }
.mod-halt p { margin: 0 0 10px; }
.mod-halt ul { margin: 0 0 10px; padding-left: 20px; }
</style>
