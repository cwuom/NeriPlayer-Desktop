<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import M3Input from '@/components/ui/M3Input.vue'
import { serverErrorMessageKey } from '@/modules/server/errors'
import type { ServerProfile } from '@/modules/server/types'
import { useServerStore } from '@/stores/server'
import { useToastStore } from '@/stores/toast'

const props = defineProps<{
  /** 正在编辑的服务器；null 表示添加 */
  profile: ServerProfile | null
}>()
const open = defineModel<boolean>('open', { required: true })

const { t } = useI18n()
const servers = useServerStore()
const toast = useToastStore()

const form = reactive({ label: '', address: '', username: '', password: '' })
const saving = ref(false)
const error = ref<unknown>(null)
let session = 0

// 密码只在窗口打开期间留在内存里
watch(open, (visible) => {
  session++
  saving.value = false
  error.value = null
  Object.assign(form, {
    label: visible ? props.profile?.label ?? '' : '',
    address: visible ? props.profile?.baseUrl ?? '' : '',
    username: visible ? props.profile?.username ?? '' : '',
    password: '',
  })
}, { immediate: true })

const usesHttp = computed(() => /^http:\/\//i.test(form.address.trim()))
const canSave = computed(() => !saving.value && (
  !!props.profile || !!(form.address.trim() && form.username.trim() && form.password)
))

async function save() {
  if (!canSave.value) return
  const current = session
  const editing = props.profile
  saving.value = true
  error.value = null
  try {
    const saved = editing
      ? await servers.update(editing, form.label.trim(), form.password)
      : await servers.add({
          label: form.label.trim(), address: form.address.trim(), username: form.username.trim(), password: form.password,
        })
    toast.success(t(editing ? 'server.updated' : 'server.added', { name: saved.label }))
    if (current === session) open.value = false
  } catch (cause) {
    if (current === session) error.value = cause
    // 窗口已经关掉时没有地方显示失败原因
    else toast.error(t(serverErrorMessageKey(cause)))
  } finally {
    if (current === session) saving.value = false
  }
}
</script>

<template>
  <M3Dialog
    v-model:open="open"
    icon="dns"
    :title="t(profile ? 'server.edit' : 'server.add')"
    :confirm-text="t(saving ? 'server.connecting' : profile ? 'server.save' : 'server.connect')"
    :confirm-disabled="!canSave"
    :busy="saving"
    @confirm="save"
  >
    <div class="server-form">
      <M3Input v-model="form.label" :label="t('server.label')" :maxlength="60" :disabled="saving" />
      <div>
        <M3Input
          v-model="form.address"
          :label="t('server.address')"
          placeholder="https://"
          autocomplete="off"
          :disabled="saving || !!profile"
        />
        <p v-if="!profile" class="server-form-hint">{{ t('server.address_help') }}</p>
        <p v-if="usesHttp" class="server-form-hint warning">{{ t('server.http_warning') }}</p>
      </div>
      <M3Input v-model="form.username" :label="t('server.username')" autocomplete="off" :disabled="saving || !!profile" />
      <div>
        <M3Input v-model="form.password" type="password" :label="t('server.password')" autocomplete="new-password" :disabled="saving" />
        <p v-if="profile" class="server-form-hint">{{ t('server.edit_help') }}</p>
      </div>
      <p v-if="error" class="server-form-error" role="alert">{{ t(serverErrorMessageKey(error)) }}</p>
    </div>
  </M3Dialog>
</template>

<style scoped lang="scss">
.server-form {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.server-form-hint,
.server-form-error {
  margin: 6px 2px 0;
  font-size: var(--fs-12);
  line-height: 1.5;
  color: var(--md-on-surface-variant);
}

.server-form-hint.warning { color: var(--md-tertiary); }
.server-form-error { margin-top: 0; font-size: var(--fs-13); color: var(--md-error); }
</style>
