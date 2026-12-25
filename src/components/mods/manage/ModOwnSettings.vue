<script setup lang="ts">
// 一个模组自己的设置项：读出来，改了马上显示，没存成就退回去
import { shallowRef, watch } from 'vue'
import { modSettings, pressModSetting, setModSetting } from '@/modules/mods/api'
import { ModSettingsDraft } from '@/modules/mods/manage/settingForm'
import type { InstalledMod, ModSettings, ModSettingValue } from '@/modules/mods/types'
import { useModManageStore } from '@/stores/mods/manage'
import ModSectionTitle from './ModSectionTitle.vue'
import ModSettingRows from './ModSettingRows.vue'

const props = defineProps<{ mod: InstalledMod, title: string }>()
const manage = useModManageStore()

const values = shallowRef<ModSettings>({})
const modId = props.mod.manifest.id
const draft = new ModSettingsDraft({
  load: () => modSettings(modId),
  save: (key, value) => setModSetting(modId, key, value),
}, (next) => { values.value = next })

const hasSettings = () => props.mod.manifest.settings.length > 0
/** 模组自己也会改设置，改过以后版本号会变 */
watch(() => props.mod.settingsRevision, () => {
  if (hasSettings()) void manage.attempt(() => draft.load())
}, { immediate: true })

let saving: Promise<boolean> = Promise.resolve(true)

function apply(key: string, value: ModSettingValue): Promise<boolean> {
  saving = manage.attempt(() => draft.set(key, value))
  return saving
}

/** 文本框离开时才保存，按钮要用到刚填的内容，先等它存好 */
async function press(key: string) {
  await saving
  await manage.attempt(() => pressModSetting(modId, key))
}
</script>

<template>
  <template v-if="mod.manifest.settings.length">
    <ModSectionTitle :title="title" />
    <ModSettingRows :settings="mod.manifest.settings" :values="values" :running="mod.running" :apply="apply" @press="press" />
  </template>
</template>
