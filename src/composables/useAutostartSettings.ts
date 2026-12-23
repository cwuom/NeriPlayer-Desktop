import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useToastStore } from '@/stores/toast'
import { getAutostartStatus, setAutostartEnabled, type AutostartStatus } from '@/modules/settings/autostart'
import { createLogger } from '@/utils/logger'

// 沿用设置页的日志作用域
const log = createLogger('settings-view')

/** 开机自启开关：状态从系统读，读不到就不显示；改失败时开关回到系统里的实际状态 */
export function useAutostartSettings() {
  const { t } = useI18n()
  const toast = useToastStore()
  const status = ref<AutostartStatus | null>(null)
  const autostartBusy = ref(false)
  const autostartSupported = computed(() => status.value?.supported === true)
  const autostartEnabled = computed(() => status.value?.enabled === true)

  async function loadAutostartStatus() {
    try {
      status.value = await getAutostartStatus()
    } catch (error) {
      log.error('Failed to read autostart status:', error)
    }
  }

  async function changeAutostart(enabled: boolean) {
    const current = status.value
    if (!current || autostartBusy.value || current.enabled === enabled) return
    autostartBusy.value = true
    // 先按点击切过去：之后的值和它不同，开关才会跟着复位
    status.value = { ...current, enabled }
    try {
      const result = await setAutostartEnabled(enabled)
      status.value = result
      // 系统没让改成（任务管理器策略、系统设置里关掉了登录项），以系统读回的为准并说明
      if (result.enabled !== enabled) toast.error(t('settings.autostart_blocked'))
    } catch (error) {
      log.error('Failed to change autostart:', error)
      // 可能只写成了一半（比如 Windows 写了 Run 项却没写成任务管理器的启用记录），重新问一次系统
      status.value = await getAutostartStatus().catch(() => current)
      const misplaced = String(error).includes('Applications folder')
      toast.error(t(misplaced ? 'settings.autostart_misplaced' : 'settings.autostart_failed'))
    } finally {
      autostartBusy.value = false
    }
  }

  void loadAutostartStatus()

  return { autostartSupported, autostartEnabled, autostartBusy, changeAutostart }
}
