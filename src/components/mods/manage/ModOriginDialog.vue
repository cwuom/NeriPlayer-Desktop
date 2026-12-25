<script setup lang="ts">
// 从链接或者粘贴的脚本安装。打不开的原因直接写在窗口里，改一改就能再试
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import M3Input from '@/components/ui/M3Input.vue'
import type { ModText } from '@/modules/mods/manage/failureText'
import { modText, useModManageStore } from '@/stores/mods/manage'

type Origin = { type: 'url' | 'text', value: string }
const origin = defineModel<Origin | null>({ required: true })
const { t } = useI18n()
const manage = useModManageStore()

const HTTPS = /^https:\/\//i
/** 关窗口的动画里还看得到内容 */
const type = ref<Origin['type']>('url')
const value = ref('')
const failure = ref<ModText | null>(null)
const link = computed(() => type.value === 'url')

watch(origin, (wanted) => {
  if (!wanted) return
  type.value = wanted.type
  value.value = wanted.value
  failure.value = null
})
watch(value, () => { failure.value = null })

async function load() {
  const text = value.value.trim()
  if (!text || manage.busy) return
  if (link.value && !HTTPS.test(text)) {
    failure.value = { key: 'mods.url_must_be_https' }
    return
  }
  failure.value = await manage.inspect({ type: type.value, value: text })
  if (!failure.value) origin.value = null
}
</script>

<template>
  <M3Dialog
    :open="!!origin"
    :title="link ? t('mods.install_url') : t('mods.create_paste')"
    :icon="link ? 'link' : 'content_paste'"
    :confirm-text="t('mods.url_load')"
    :confirm-disabled="!value.trim() || manage.busy"
    :busy="manage.busy"
    @update:open="origin = null"
    @confirm="load"
  >
    <div class="mod-origin">
      <p>{{ link ? t('mods.url_hint') : t('mods.install_text_hint') }}</p>
      <M3Input v-if="link" v-model="value" placeholder="https://" autocomplete="off" :disabled="manage.busy" @enter="load" />
      <textarea v-else v-model="value" :aria-label="t('mods.create_paste')" :disabled="manage.busy" spellcheck="false" rows="10" />
      <p v-if="failure" class="failure" role="alert">{{ modText(failure) }}</p>
    </div>
  </M3Dialog>
</template>

<style scoped>
.mod-origin { white-space: normal; }
.mod-origin p { margin: 0 0 12px; }
.mod-origin .failure { margin: 12px 0 0; color: var(--md-error); overflow-wrap: anywhere; }

.mod-origin textarea {
  box-sizing: border-box;
  width: 100%;
  padding: 10px 12px;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface);
  font-family: var(--font-mono);
  font-size: var(--fs-12);
  line-height: 1.5;
  resize: vertical;
  outline: none;
}

.mod-origin textarea:focus { border-color: var(--md-primary); }
</style>
