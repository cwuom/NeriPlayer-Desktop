import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import {
  plannedDownloadBytes,
  shouldAutoCheck,
  shouldPrompt,
  updateErrorCode,
  updateErrorMessage,
  type UpdateCheck,
  type UpdateErrorCode,
  type UpdateProgress,
} from '@/modules/update/updateModel'
import { preloadedUserData } from '@/modules/persistence/userData'
import { createLogger } from '@/utils/logger'
import i18n from '@/i18n'
import { useToastStore } from '@/stores/toast'
import { useGitHubProxyStore } from '@/stores/update/githubProxy'
import { readPreference, writePreference } from '@/stores/update/localPreference'

const log = createLogger('update')

export type UpdatePhase =
  | 'idle' | 'checking' | 'upToDate' | 'available' | 'downloading' | 'ready' | 'installing' | 'error' | 'disabled'

const PROGRESS_EVENT = 'update:progress'
const AUTO_CHECK_KEY = 'neri.update.autoCheck'
const SKIPPED_KEY = 'neri.update.skippedVersion'
const LAST_CHECK_KEY = 'neri.update.lastCheckAt'
/** 已经问过要不要开启 GitHub 代理，启动时的检查不再为此打扰 */
const PROXY_OFFERED_KEY = 'neri.update.githubProxyOffered'
/** 等别的网站回应的上限。后端连接 10 秒不通才换备用线路，要留出它回应的时间 */
const PROBE_TIMEOUT_MS = 15_000

/** 窗口藏在托盘里时，等它露面再做 */
function whenVisible(action: () => void) {
  if (!document.hidden) return action()
  const onChange = () => {
    if (document.hidden) return
    document.removeEventListener('visibilitychange', onChange)
    action()
  }
  document.addEventListener('visibilitychange', onChange)
}

export const useUpdateStore = defineStore('update', () => {
  const phase = ref<UpdatePhase>('idle')
  const check = ref<UpdateCheck | null>(null)
  const progress = ref<UpdateProgress | null>(null)
  const errorCode = ref<UpdateErrorCode | null>(null)
  /** 出错的环节，决定界面上「重试」做什么 */
  const errorStage = ref<'check' | 'download' | 'install' | null>(null)
  const dialogOpen = ref(false)
  const proxy = useGitHubProxyStore()
  // 默认关闭：只有用户在设置里打开过才在启动时联网检查
  const autoCheck = ref(readPreference(AUTO_CHECK_KEY) === '1')
  const skippedVersion = ref(readPreference(SKIPPED_KEY))
  const lastCheckAt = ref<number | null>(Number(readPreference(LAST_CHECK_KEY)) || null)

  // 轻量模式重建的页面接回已下载好的更新：安装包一直留在原生端，不用重新检查、下载
  const staged = preloadedUserData()?.trayRestore?.snapshot.stagedUpdate
  if (staged) {
    check.value = staged
    phase.value = 'ready'
  }

  /** 这次下载的取消。后端只在传文件时收得到取消，之前的准备和失败后的收尾靠它停下 */
  let cancellation = new AbortController()

  const busy = computed(() => ['checking', 'downloading', 'installing'].includes(phase.value))
  const hasUpdate = computed(() => check.value?.status === 'available')
  /** 连不上 GitHub，代理又没开：问用户要不要开启 */
  const offerProxy = computed(() => phase.value === 'error' && errorCode.value === 'network' && !proxy.enabled)

  function fail(stage: 'check' | 'download' | 'install', error: unknown, code = updateErrorCode(error)) {
    errorCode.value = code
    errorStage.value = stage
    phase.value = 'error'
    log.warn(`update ${stage} failed: ${updateErrorMessage(error)}`)
  }

  // 后台的结果只弹一条可点的通知，不直接弹窗打断正在做的事
  function notify(text: string) {
    useToastStore().show(text, 'info', {
      duration: 10_000,
      action: { label: i18n.global.t('update.view'), handler: () => { dialogOpen.value = true } },
    })
  }

  /** 连不上 GitHub 时问要不要开启代理。用户正等着结果就打开窗口，否则发一条通知 */
  function askAboutProxy(waiting: boolean) {
    if (waiting && offerProxy.value) dialogOpen.value = true
    whenVisible(() => {
      if (!offerProxy.value) return
      writePreference(PROXY_OFFERED_KEY, '1')
      if (!dialogOpen.value) notify(i18n.global.t('update.toast_blocked'))
    })
  }

  /** 网易云连得上，才能断定是 GitHub 被挡住，而不是电脑上不了网 */
  async function otherSitesReachable(): Promise<boolean> {
    const probe = invoke<boolean>('probe_platform_connectivity', { platform: 'netease' })
    const timeout = new Promise<boolean>(resolve => { setTimeout(() => resolve(false), PROBE_TIMEOUT_MS) })
    return Promise.race([probe, timeout]).catch(() => false)
  }

  /** 连着 Wi-Fi 但路由器断了网时，后端看不出来。这时开代理、换代理都没用，不能那样提示 */
  async function reasonOf(error: unknown): Promise<UpdateErrorCode> {
    const code = updateErrorCode(error)
    const unreachable = code === 'network' || code === 'proxyUnreachable'
    return unreachable && !await otherSitesReachable() ? 'offline' : code
  }

  // 启动时的静默检查失败（离线、被墙）不打扰用户，回到初始状态。
  // 只有确定是 GitHub 被挡住时提醒一次，否则打开了自动检查的人永远收不到更新，也不知道为什么
  async function settleBackgroundFailure(error: unknown) {
    log.info(`background update check failed: ${updateErrorMessage(error)}`)
    const blocked = updateErrorCode(error) === 'network' && !readPreference(PROXY_OFFERED_KEY) && !proxy.enabled
      && await otherSitesReachable()
    // 等结果的时候用户可能已经自己开启了代理
    if (blocked && !proxy.enabled) {
      fail('check', error)
      askAboutProxy(false)
    } else {
      phase.value = 'idle'
    }
  }

  async function settleFailedCheck(manual: boolean, error: unknown) {
    if (updateErrorCode(error) === 'cancelled') {
      // 检查途中关掉或换了代理
      phase.value = 'idle'
      dialogOpen.value = false
    } else if (manual) {
      fail('check', error, await reasonOf(error))
      askAboutProxy(true)
    } else {
      await settleBackgroundFailure(error)
    }
  }

  async function checkForUpdates(options: { manual: boolean }) {
    if (busy.value) return
    phase.value = 'checking'
    errorCode.value = null
    try {
      await proxy.apply()
      const result = await invoke<UpdateCheck>('update_check')
      check.value = result
      lastCheckAt.value = Date.now()
      writePreference(LAST_CHECK_KEY, String(lastCheckAt.value))
      phase.value = result.status === 'available' ? 'available' : result.status
      if (shouldPrompt(result, skippedVersion.value, options.manual)) {
        if (options.manual) dialogOpen.value = true
        else notify(i18n.global.t('update.toast_available', { version: result.latestVersion ?? '' }))
      }
    } catch (error) {
      await settleFailedCheck(options.manual, error)
    }
  }

  async function settleFailedDownload(error: unknown, signal: AbortSignal) {
    const aborted = new Promise<UpdateErrorCode>(resolve => {
      if (signal.aborted) resolve('cancelled')
      signal.addEventListener('abort', () => resolve('cancelled'))
    })
    const code = await Promise.race([aborted, reasonOf(error)])
    if (code === 'cancelled') {
      phase.value = 'available'
    } else {
      fail('download', error, code)
      askAboutProxy(false)
    }
  }

  async function download() {
    if (busy.value || !check.value?.inApp) return
    phase.value = 'downloading'
    errorCode.value = null
    cancellation = new AbortController()
    const { signal } = cancellation
    progress.value = { downloaded: 0, total: plannedDownloadBytes(check.value) }
    let unlisten: UnlistenFn | null = null
    try {
      unlisten = await listen<UpdateProgress>(PROGRESS_EVENT, event => { progress.value = event.payload })
      await proxy.apply()
      if (!signal.aborted) await invoke('update_download')
      phase.value = signal.aborted ? 'available' : 'ready'
    } catch (error) {
      await settleFailedDownload(error, signal)
    } finally {
      unlisten?.()
    }
  }

  async function cancelDownload() {
    if (phase.value !== 'downloading') return
    cancellation.abort()
    try {
      await invoke('update_cancel')
    } catch (error) {
      log.warn(`cancel update failed: ${updateErrorMessage(error)}`)
    }
  }

  /** 成功时后端会重启应用，这里不会再收到结果 */
  async function install() {
    if (phase.value !== 'ready') return
    phase.value = 'installing'
    try {
      await invoke('update_install')
    } catch (error) {
      fail('install', error)
    }
  }

  /**
   * 总是先重新检查：找到的版本可能已经下架或换过文件，后端也可能没有了更新会话，照旧下载只会一直失败。
   * 刚才在下载或安装、版本又没变，就接着下载，已校验的文件会被复用
   */
  async function retry() {
    const resume = errorStage.value !== 'check'
    const version = check.value?.latestVersion
    await checkForUpdates({ manual: true })
    if (resume && phase.value === 'available' && check.value?.latestVersion === version) await download()
  }

  /** 用户看过说明、同意之后：开启代理，接着做刚才没做成的事 */
  function enableProxyAndRetry() {
    proxy.setEnabled(true)
    void retry()
  }

  function skipCurrentVersion() {
    skippedVersion.value = check.value?.latestVersion ?? null
    writePreference(SKIPPED_KEY, skippedVersion.value)
    dialogOpen.value = false
  }

  function setAutoCheck(enabled: boolean) {
    autoCheck.value = enabled
    writePreference(AUTO_CHECK_KEY, enabled ? '1' : '0')
  }

  async function checkOnLaunch() {
    // 用户已经自己检查过、正看着结果时不再检查，免得把那个结果盖掉
    if (!autoCheck.value || phase.value !== 'idle' || !shouldAutoCheck(lastCheckAt.value, Date.now())) return
    await checkForUpdates({ manual: false })
  }

  function openDialog() {
    dialogOpen.value = true
  }

  /** 轻量模式释放页面时交出已下载好、还没安装的更新 */
  function stagedForTray(): UpdateCheck | null {
    return phase.value === 'ready' ? check.value : null
  }

  return {
    phase, check, progress, errorCode, errorStage, dialogOpen, autoCheck, skippedVersion, lastCheckAt,
    busy, hasUpdate, offerProxy,
    checkForUpdates, download, cancelDownload, install, retry, enableProxyAndRetry, skipCurrentVersion, setAutoCheck, checkOnLaunch, openDialog,
    stagedForTray,
  }
})
