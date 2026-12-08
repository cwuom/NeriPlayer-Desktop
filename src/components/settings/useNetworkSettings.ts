import { computed, ref, type Ref } from 'vue'
import { storeToRefs } from 'pinia'
import { useI18n } from 'vue-i18n'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { isValidLtNickname } from '@/stores/listenTogether/protocol'
import {
  DNS_PROVIDERS,
  dohEndpointLabel,
  parseDohEndpoint,
  parseProxyEndpoint,
  proxyEndpointFromFields,
  type ProxyKind,
} from '@/modules/settings/networkRoute'
import { settingsLog as log, type SettingsIpc } from './settingsShared'

/** 对话框里的代理类型：off 表示关闭自定义代理 */
export type ProxyChoice = 'off' | ProxyKind
/** DoH 选项：空串为系统 DNS，其余为预设地址或 custom */
export const CUSTOM_DOH = 'custom'

/** 网络相关：自定义代理、代理绕过、DoH、YouTube 连通性探测，以及一起听的身份与昵称 */
export function useNetworkSettings(ipc: SettingsIpc) {
  const { t } = useI18n()
  const toast = useToastStore()
  const lt = useListenTogetherStore()
  const {
    bypassProxy, networkProxyEndpoint, networkDohEndpoint, internationalizationEnabled, ltNickname,
  } = storeToRefs(useSettingsStore())

  // 网络：自定义代理与 DoH，对齐 Android 网络设置；后端校验并重建客户端后才写进设置
  const customProxy = computed(() => parseProxyEndpoint(networkProxyEndpoint.value))
  const dohSummary = computed(() => dohEndpointLabel(networkDohEndpoint.value) ?? t('settings.network_system_dns'))
  const networkApplying = ref(false)
  // 每打开一次对话框加一：提交等待期间用户可能已关掉再打开，迟到的结果不能关掉后开的那次
  let dialogSession = 0

  const showProxyDialog = ref(false)
  const proxyChoice = ref<ProxyChoice>('off')
  const proxyHost = ref('')
  const proxyPort = ref('8080')
  const pendingProxyEndpoint = computed(() => proxyChoice.value === 'off'
    ? ''
    : proxyEndpointFromFields(proxyChoice.value, proxyHost.value, proxyPort.value))

  // 打开时按设置填的草稿；提交结果回来时草稿没动过，就换成新设置
  let proxyDraftBase: string | null = ''
  function fillProxyDraft() {
    const current = customProxy.value
    proxyChoice.value = current?.kind ?? 'off'
    proxyHost.value = current?.host ?? ''
    proxyPort.value = String(current?.port ?? 8080)
    proxyDraftBase = pendingProxyEndpoint.value
  }

  function openProxyDialog() {
    fillProxyDraft()
    dialogSession += 1
    showProxyDialog.value = true
  }

  const showDohDialog = ref(false)
  const dohChoice = ref('')
  const dohCustomUrl = ref('')
  const pendingDohEndpoint = computed(() => dohChoice.value === CUSTOM_DOH
    ? parseDohEndpoint(dohCustomUrl.value)
    : dohChoice.value)

  let dohDraftBase: string | null = ''
  function fillDohDraft() {
    const current = networkDohEndpoint.value
    const preset = DNS_PROVIDERS.some(provider => provider.url === current)
    dohChoice.value = preset ? current : current ? CUSTOM_DOH : ''
    dohCustomUrl.value = preset ? '' : current
    dohDraftBase = pendingDohEndpoint.value
  }

  function openDohDialog() {
    fillDohDraft()
    dialogSession += 1
    showDohDialog.value = true
  }

  function syncProxyDraft() {
    if (pendingProxyEndpoint.value === proxyDraftBase) fillProxyDraft()
  }

  function syncDohDraft() {
    if (pendingDohEndpoint.value === dohDraftBase) fillDohDraft()
  }

  // 提交期间关掉又重开的对话框留着；它按旧设置填的草稿若还没改，换成刚生效的设置，免得再确认时撤销
  function settleDialog(session: number, dialog: Ref<boolean>, syncDraft: () => void) {
    if (session === dialogSession) dialog.value = false
    else if (dialog.value) syncDraft()
  }

  async function submitNetworkEndpoints(
    proxyEndpoint: string | null,
    dohEndpoint: string | null,
    dialog: Ref<boolean>,
    syncDraft: () => void,
  ) {
    if (proxyEndpoint === null || dohEndpoint === null || networkApplying.value) return
    networkApplying.value = true
    const session = dialogSession
    try {
      const applied = await ipc.setNetworkEndpoints(proxyEndpoint, dohEndpoint)
      networkProxyEndpoint.value = applied.proxyEndpoint
      networkDohEndpoint.value = applied.dohEndpoint
      settleDialog(session, dialog, syncDraft)
    } catch (e) {
      log.error('Failed to apply network endpoints:', e)
      toast.error(t('settings.network_apply_failed'))
    } finally {
      networkApplying.value = false
    }
  }

  const saveProxyEndpoint = () => submitNetworkEndpoints(
    pendingProxyEndpoint.value, networkDohEndpoint.value, showProxyDialog, syncProxyDraft,
  )
  const saveDohEndpoint = () => submitNetworkEndpoints(
    networkProxyEndpoint.value, pendingDohEndpoint.value, showDohDialog, syncDohDraft,
  )

  // 网络：绕过代理
  async function handleBypassProxyChange(val: boolean) {
    const previous = bypassProxy.value
    bypassProxy.value = val
    try {
      await ipc.setBypassProxy(val)
    } catch (e) {
      log.error('Failed to set bypass proxy:', e)
      bypassProxy.value = previous
      toast.error(t('settings.bypass_proxy_failed'))
    }
  }

  // YouTube 国际化
  const intlChecking = ref(false)

  // 对齐 Android：开关直接生效。开启时只探测传输层连通性并提示，不回退用户的选择
  async function handleIntlToggle(val: boolean) {
    if (intlChecking.value) return
    internationalizationEnabled.value = val
    if (!val) return
    intlChecking.value = true
    try {
      const reachable = await ipc.probePlatformConnectivity('youtube')
      if (!reachable) toast.show(t('settings.intl_check_failed'), 'info')
    } catch (error) {
      log.warn('YouTube connectivity probe failed:', error)
    } finally {
      intlChecking.value = false
    }
  }

  // 一起听
  const showResetLtIdentityConfirm = ref(false)

  function confirmResetLtIdentity() {
    showResetLtIdentityConfirm.value = false
    if (lt.resetIdentity()) toast.success(t('listen_together.identity_reset'))
    else toast.error(t('listen_together.reset_identity_in_room'))
  }

  // 与协议校验同一规则：去首尾空白，空值回到默认昵称，非法值不保存
  function handleLtNicknameChange(event: Event) {
    const input = event.target as HTMLInputElement
    const value = input.value.trim()
    if (value && !isValidLtNickname(value)) {
      toast.error(t('listen_together.invalid_nickname'))
      input.value = ltNickname.value
      return
    }
    ltNickname.value = value
    input.value = value
  }

  return {
    customProxy,
    dohSummary,
    networkApplying,
    showProxyDialog,
    proxyChoice,
    proxyHost,
    proxyPort,
    pendingProxyEndpoint,
    openProxyDialog,
    saveProxyEndpoint,
    showDohDialog,
    dohChoice,
    dohCustomUrl,
    pendingDohEndpoint,
    openDohDialog,
    saveDohEndpoint,
    handleBypassProxyChange,
    intlChecking,
    handleIntlToggle,
    showResetLtIdentityConfirm,
    confirmResetLtIdentity,
    handleLtNicknameChange,
  }
}

export type NetworkSettings = ReturnType<typeof useNetworkSettings>
