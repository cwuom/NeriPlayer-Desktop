import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { allowedProxies, chosenProxies, parseProxyAddress, proxyHosts } from '@/modules/update/githubProxy'
import { updateErrorMessage } from '@/modules/update/updateModel'
import { createLogger } from '@/utils/logger'
import { readPreference, writePreference } from './localPreference'

const log = createLogger('update')

const ENABLED_KEY = 'neri.update.githubProxyEnabled'
const ADDRESS_KEY = 'neri.update.githubProxyAddress'

/** GitHub 代理的开关和地址。后端自己不存，只连这里告诉它的代理 */
export const useGitHubProxyStore = defineStore('githubProxy', () => {
  const savedAddress = readPreference(ADDRESS_KEY) ?? ''
  /** 自定义代理地址，空串为自动选择 */
  const address = ref(parseProxyAddress(savedAddress) ?? '')
  // 默认关闭。存下的地址认不出来时也当作关闭，不能悄悄换成用户没同意过的内置代理
  const enabled = ref(readPreference(ENABLED_KEY) === '1' && address.value === savedAddress)
  /** 开启后会连接的域名，写进询问里给用户看 */
  const hosts = computed(() => proxyHosts(chosenProxies(address.value)))

  let applied: Promise<void> = Promise.resolve()

  /** 把现在允许的代理告诉后端，返回时已经换好。排队发送，连着改几次时以最后一次为准 */
  function apply(): Promise<void> {
    applied = applied
      .catch(() => {})
      .then(() => invoke<void>('update_set_proxies', {
        proxies: allowedProxies({ enabled: enabled.value, address: address.value }),
      }))
    return applied
  }

  // 关掉代理或换地址后马上通知后端：正在用旧代理的检查和下载会停下。
  // 没通知到也不会误用，每次检查和下载之前都会重新告诉一遍
  function applySoon() {
    apply().catch(error => log.warn(`apply GitHub proxies failed: ${updateErrorMessage(error)}`))
  }

  function setEnabled(value: boolean) {
    enabled.value = value
    writePreference(ENABLED_KEY, value ? '1' : null)
    applySoon()
  }

  /** 传整理好的地址；空串为自动选择 */
  function setAddress(value: string) {
    address.value = value
    writePreference(ADDRESS_KEY, value || null)
    applySoon()
  }

  return { enabled, address, hosts, apply, setEnabled, setAddress }
})
