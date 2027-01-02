import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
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

  const reported = ref(STARTING)
  /** 报告里只有出错时不带端口，记下说的是哪个，换端口后不再当成新端口的错 */
  const reportedPort = ref<number | null>(null)
  const status = computed(() => (reported.value.error && reportedPort.value !== port.value ? STARTING : reported.value))
  const confirmingReset = ref(false)
  const resetting = ref(false)
  const portInvalid = ref(false)

  const address = computed(() => `http://127.0.0.1:${port.value}`)
  const running = computed(() => status.value.port === port.value)
  const statusText = computed(() => {
    if (running.value) return address.value
    return status.value.error ? t(`lyrics_api.${status.value.error}`, { port: port.value }) : t('lyrics_api.starting')
  })

  function accept(next: LyricsApiStatus) {
    reported.value = next
    reportedPort.value = port.value
  }

  let disposed = false
  let unlisten: (() => void) | null = null
  onMounted(async () => {
    try {
      let heard = false
      const stop = await onLyricsApiStatus((next) => {
        heard = true
        accept(next)
      })
      if (disposed) return stop()
      unlisten = stop
      const current = await getLyricsApiStatus()
      // 查询期间收到的通知更新，不能拿查到的旧状态盖掉
      if (!heard) accept(current)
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
