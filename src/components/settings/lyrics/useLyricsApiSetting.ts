import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'
import { useI18n } from 'vue-i18n'
import {
  getLyricsApiStatus,
  getLyricsApiToken,
  onLyricsApiStatus,
  resetLyricsApiToken,
  type LyricsApiStatus,
} from '@/modules/lyricsApi/client'
import { isLyricsApiPort, MAX_LYRICS_API_PORT, MIN_LYRICS_API_PORT } from '@/modules/lyricsApi/port'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { writeClipboardText } from '@/utils/clipboard'
import { summarizeLogError } from '@/utils/logSanitizer'
import { settingsLog as log } from '../settingsShared'

const STARTING: LyricsApiStatus = { port: null, error: null }
const portRange = { min: MIN_LYRICS_API_PORT, max: MAX_LYRICS_API_PORT }

/** 「允许其他软件读取歌词」：开关与端口存设置，运行状态以后端报告为准 */
export function useLyricsApiSetting() {
  const { t } = useI18n()
  const toast = useToastStore()
  const { localLyricsApiEnabled: enabled, localLyricsApiPort: port } = storeToRefs(useSettingsStore())

  const status = ref(STARTING)
  const confirmingReset = ref(false)
  const resetting = ref(false)
  const portInvalid = ref(false)

  const address = computed(() => `http://127.0.0.1:${port.value}`)
  const running = computed(() => status.value.port === port.value)
  const statusText = computed(() => {
    if (running.value) return address.value
    return status.value.error ? t(`lyrics_api.${status.value.error}`, { port: port.value }) : t('lyrics_api.starting')
  })

  // 设置保存后后端才会启停，这之前手上的状态说的是改动之前的事
  watch([enabled, port], () => { status.value = STARTING }, { flush: 'sync' })

  let disposed = false
  let unlisten: (() => void) | null = null
  onMounted(async () => {
    try {
      const stop = await onLyricsApiStatus((next) => { status.value = next })
      if (disposed) return stop()
      unlisten = stop
      status.value = await getLyricsApiStatus()
    } catch (error) {
      log.error('Lyrics API status not read:', summarizeLogError(error))
    }
  })
  onBeforeUnmount(() => {
    disposed = true
    unlisten?.()
  })

  /** 填错时留着原来的端口，并说明能填什么 */
  function changePort(input: HTMLInputElement) {
    const next = Number(input.value)
    portInvalid.value = !isLyricsApiPort(next)
    if (portInvalid.value) input.value = String(port.value)
    else port.value = next
  }

  async function copy(read: () => string | Promise<string>, done: string) {
    try {
      await writeClipboardText(await read())
      toast.success(t(done))
    } catch (error) {
      log.error('Lyrics API value not copied:', summarizeLogError(error))
      toast.error(t('lyrics_api.copy_failed'))
    }
  }
  const copyAddress = () => copy(() => address.value, 'lyrics_api.address_copied')
  const copyToken = () => copy(getLyricsApiToken, 'lyrics_api.token_copied')

  async function resetToken() {
    confirmingReset.value = false
    if (resetting.value) return
    resetting.value = true
    try {
      await resetLyricsApiToken()
      toast.success(t('lyrics_api.reset_done'))
    } catch (error) {
      log.error('Lyrics API token not replaced:', summarizeLogError(error))
      toast.error(t('lyrics_api.reset_failed'))
    } finally {
      resetting.value = false
    }
  }

  return {
    enabled, port, portRange, portInvalid, running, status, statusText, confirmingReset, resetting,
    changePort, copyAddress, copyToken, resetToken,
  }
}
