<script setup lang="ts">
// 登录模组的音源。表单、扫码和网页由模组声明，窗口由应用来画，填写的内容只在内存里经过
import { computed, onBeforeUnmount, reactive, ref, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import M3Input from '@/components/ui/M3Input.vue'
import SegmentedControl from '@/components/ui/SegmentedControl.vue'
import { checkModQr, confirmModWebLogin, loginMod, loginModOnWeb, startModQr } from '@/modules/mods/api'
import {
  canRenewCode, confirmsByHand, LOGIN_IDLE, loginWays, ModLogin, type ModLoginState, type ModLoginWay,
} from '@/modules/mods/manage/login'
import type { InstalledMod, ModLoginSpec } from '@/modules/mods/types'
import { modText, useModManageStore } from '@/stores/mods/manage'
import ModQrPane from './ModQrPane.vue'

const props = defineProps<{ mod: InstalledMod, spec: ModLoginSpec }>()
const emit = defineEmits<{ close: [] }>()
const { t } = useI18n()
const manage = useModManageStore()

const id = props.mod.manifest.id
const ways = loginWays(props.spec)
const byHand = confirmsByHand(props.spec)
const open = ref(true)
const way = ref<ModLoginWay>(ways[0] ?? 'form')
const typed = reactive<Record<string, string>>(Object.fromEntries(props.spec.fields.map(({ key }) => [key, ''])))
const state = shallowRef<ModLoginState>(LOGIN_IDLE)

const session = new ModLogin({
  login: ({ values, hosts }) => loginMod(id, values, hosts),
  startQr: () => startModQr(id),
  checkQr: ticket => checkModQr(id, ticket),
  openWeb: () => loginModOnWeb(id),
}, (next) => { state.value = next })

const wayOptions = computed(() => ways.map(value => ({ value, label: t(WAY_TITLES[value]) })))
const title = computed(() => t('mods.login_title', [props.mod.contributions.source?.name || props.mod.manifest.name]))
const notice = computed(() =>
  t(way.value === 'form' ? 'mods.login_notice' : 'mods.login_notice_session', [props.mod.manifest.name]))
/** 已经交出去的不能反悔。二维码随时可以不扫 */
const submitting = computed(() => state.value.busy && way.value !== 'qr')
const waitingWeb = computed(() => state.value.busy && way.value === 'web')
const codeText = computed(() => {
  const code = state.value.code
  if (!code) return ''
  if (code.state === 'waiting') return code.hint || t('mods.login_qr_waiting')
  return t(code.state === 'expired' ? 'mods.login_qr_expired' : 'mods.login_qr_scanned')
})
const confirmText = computed(() => {
  if (submitting.value) return t('mods.login_busy')
  return t(CONFIRM_TITLES[way.value])
})
/** 二维码还能用时没有什么可确认的 */
const confirmable = computed(() => way.value !== 'qr' || canRenewCode(state.value))

watch(way, (picked) => {
  session.reset()
  if (picked === 'qr') void session.showCode()
}, { immediate: true })
watch(() => state.value.done, (done) => { if (done) close() })
onBeforeUnmount(() => session.reset())

function close() {
  open.value = false
  emit('close')
}

function confirm() {
  if (state.value.busy) return
  if (way.value === 'form') void session.submit(props.spec, typed)
  else if (way.value === 'web') void session.openWeb()
  else void session.showCode()
}

async function logout() {
  if (await manage.logout(id)) close()
}
</script>

<script lang="ts">
const WAY_TITLES: Record<ModLoginWay, string> = { web: 'mods.login_way_web', form: 'mods.login_way_form', qr: 'mods.login_way_qr' }
const CONFIRM_TITLES: Record<ModLoginWay, string> = { web: 'mods.login_web_open', form: 'mods.login', qr: 'mods.login_qr_renew' }
</script>

<template>
  <M3Dialog :open="open" :title="title" icon="login" :busy="submitting" @update:open="close" @confirm="confirm">
    <div class="mod-login">
      <SegmentedControl v-if="ways.length > 1" v-model="way" :options="wayOptions" :label="title" :disabled="submitting" />
      <p class="notice">{{ notice }}</p>
      <p v-if="spec.hint">{{ spec.hint }}</p>

      <template v-if="way === 'form'">
        <M3Input
          v-for="field in spec.fields"
          :key="field.key"
          v-model="typed[field.key]"
          :label="field.title"
          :type="field.type === 'password' ? 'password' : 'text'"
          :placeholder="field.placeholder"
          :disabled="submitting"
          :maxlength="2000"
          autocomplete="off"
        />
      </template>
      <template v-else-if="way === 'web'">
        <p v-if="spec.web" class="address">{{ spec.web.url }}</p>
        <p>{{ byHand ? t('mods.login_web_by_hand') : t('mods.login_web_automatic') }}</p>
        <p v-if="waitingWeb" role="status">{{ t('mods.login_web_waiting') }}</p>
      </template>
      <template v-else>
        <ModQrPane v-if="state.code" :text="state.code.text" :label="codeText" :faded="state.code.state === 'expired'" />
        <div v-else-if="state.busy" class="material-symbols-rounded waiting" aria-hidden="true">progress_activity</div>
        <p class="code-text" role="status">{{ codeText }}</p>
      </template>
      <p v-if="state.error" class="error" role="alert">{{ modText(state.error) }}</p>
    </div>

    <template #actions="{ close: dismiss }">
      <button v-if="mod.accountExpired" type="button" class="m3-btn tonal" :class="{ disabled: submitting }" :disabled="submitting" @click="logout">{{ t('mods.logout') }}</button>
      <button type="button" class="m3-btn tonal" :class="{ disabled: submitting }" :disabled="submitting" @click="dismiss">{{ t('common.cancel') }}</button>
      <button v-if="waitingWeb && byHand" type="button" class="m3-btn filled" @click="manage.attempt(confirmModWebLogin)">{{ t('mods.login_web_done') }}</button>
      <button v-else-if="confirmable" type="button" class="m3-btn filled" :class="{ disabled: state.busy }" :disabled="state.busy" @click="confirm">{{ confirmText }}</button>
    </template>
  </M3Dialog>
</template>

<style scoped lang="scss">
.mod-login {
  white-space: normal;
  overflow-wrap: anywhere;

  p { margin: 12px 0; }
  .notice, .error { color: var(--md-error); font-size: var(--fs-12); }
  .address { font-family: var(--font-mono); font-size: var(--fs-11); }
  .code-text { text-align: center; }
}

.waiting {
  display: block;
  width: 32px;
  margin: 88px auto;
  color: var(--md-primary);
  font-size: 32px;
  animation: mod-login-spin 1s linear infinite;
}

@keyframes mod-login-spin { to { transform: rotate(360deg); } }
</style>
