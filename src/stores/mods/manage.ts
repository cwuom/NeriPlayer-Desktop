// 模组管理页的全部操作：装、更新、开关、授权和卸载。改完后端会通知，列表由 useModsStore 自己再读一次
import { computed, ref, shallowRef } from 'vue'
import { defineStore } from 'pinia'
import i18n from '@/i18n'
import {
  askModAgain, chooseModHome, clearModStorage, disableAllMods, discardMod, exportMod, exportNameOfMod, inspectMod, installMod,
  logoutMod, modHaltsSeen, openModPage, setLxMode, setModEnabled, setModGranted, setModQuality, setModSynced, uninstallMod,
  type ModOrigin,
} from '@/modules/mods/api'
import { isDeclined } from '@/modules/mods/failure'
import { failureText, tellText, type ModText } from '@/modules/mods/manage/failureText'
import { switchedOn } from '@/modules/mods/manage/overview'
import type { ModSync } from '@/modules/mods/source/syncs'
import type { InstalledMod, LxMode, ModPreview } from '@/modules/mods/types'
import { createLogger } from '@/utils/logger'
import { useToastStore } from '../toast'
import { useModsStore } from './index'

const log = createLogger('mods')

export const modText = (text: ModText): string => tellText((key, args) => i18n.global.t(key, args), text)

export const useModManageStore = defineStore('modManage', () => {
  const mods = useModsStore()
  const toast = useToastStore()

  /** 正在读取或者安装，一次只做一件 */
  const busy = ref(false)
  /** 等待用户确认安装的模组 */
  const preview = shallowRef<ModPreview | null>(null)
  /** 详情页开着的模组 */
  const openedId = ref<string | null>(null)
  /** 正在登录哪个模组的音源，登录窗口在应用的哪一页都能打开 */
  const signingInId = ref<string | null>(null)
  const signingIn = computed(() => (signingInId.value ? mods.find(signingInId.value) : null))
  /** 应用替用户停用了、还没有告诉他的 */
  const halted = computed(() => mods.mods.filter(mod => mod.haltNews))

  /** 用户自己没同意的不用再说一遍 */
  function tellFailure(error: unknown): void {
    if (isDeclined(error)) return
    log.warn('mod operation failed:', error)
    toast.error(modText(failureText(error)))
  }

  /** 做成了是 true，没做成时已经告诉过用户 */
  async function attempt(action: () => Promise<unknown>): Promise<boolean> {
    try {
      await action()
      return true
    } catch (error) {
      tellFailure(error)
      return false
    }
  }

  async function exclusive<T>(otherwise: T, action: () => Promise<T>): Promise<T> {
    if (busy.value) return otherwise
    busy.value = true
    try {
      return await action()
    } finally {
      busy.value = false
    }
  }

  // region 安装和更新

  /** 打不开时返回原因，由填地址的窗口显示 */
  const inspect = (origin: ModOrigin): Promise<ModText | null> => exclusive<ModText | null>(null, async () => {
    try {
      preview.value = await inspectMod(origin)
      return null
    } catch (error) {
      log.warn('the mod was not opened:', error)
      return failureText(error)
    }
  })

  async function openPath(path: string): Promise<void> {
    const failure = await inspect({ type: 'path', value: path })
    if (failure) toast.error(modText(failure))
  }

  async function chooseFile(): Promise<void> {
    const { open } = await import('@tauri-apps/plugin-dialog')
    const path = await open({ multiple: false, directory: false, filters: [{ name: i18n.global.t('mods.page_title'), extensions: ['zip', 'js'] }] })
    if (typeof path === 'string') await openPath(path)
  }

  /** 更新走和安装一样的确认页，新增的权限和主机在那里标出来 */
  const checkUpdate = (mod: InstalledMod): Promise<void> => exclusive(undefined, async () => {
    await attempt(async () => {
      const found = await inspectMod({ type: 'url', value: mod.manifest.updateUrl })
      const same = found.manifest.id === mod.manifest.id
      if (same && !found.unchanged) {
        preview.value = found
        return
      }
      await discardMod()
      if (same) toast.show(i18n.global.t('mods.update_none'))
      else toast.error(i18n.global.t('mods.update_other', [found.manifest.id]))
    })
  })

  function cancelInstall(): void {
    if (!preview.value) return
    preview.value = null
    void discardMod().catch(error => log.warn('the mod was not discarded:', error))
  }

  /** 装上以后打开它的详情，能直接看到设置和登录 */
  const install = (granted: string[]): Promise<void> => exclusive(undefined, async () => {
    const wanted = preview.value
    if (!wanted) return
    await attempt(async () => {
      const mod = await installMod(wanted.sha256, granted)
      const { name, id, kind } = mod.manifest
      if (mod.halt) toast.error(i18n.global.t('mods.installed_with_error', [name]))
      else toast.success(i18n.global.t('mods.installed', [name]))
      await mods.refresh()
      if (kind !== 'lx') openedId.value = id
    })
    preview.value = null
  })

  // endregion

  const setEnabled = (modId: string, on: boolean) => attempt(() => setModEnabled(modId, on))
  const setGranted = (modId: string, permission: string, on: boolean) => attempt(() => setModGranted(modId, permission, on))
  const askAgain = (modId: string, key: string) => attempt(() => askModAgain(modId, key))
  const chooseLxMode = (mode: LxMode) => attempt(() => setLxMode(mode))
  const chooseHome = (modId: string | null) => attempt(() => chooseModHome(modId))
  const chooseQuality = (modId: string, download: boolean, level: string) =>
    attempt(() => setModQuality(modId, download, level || null))
  const setSynced = (modId: string, sync: ModSync, on: boolean) => attempt(() => setModSynced(modId, sync, on))
  const logout = (modId: string) => attempt(() => logoutMod(modId))
  const openPage = (url: string) => attempt(() => openModPage(url))
  const haltsSeen = () => attempt(modHaltsSeen)

  async function disableAll(): Promise<void> {
    const count = mods.mods.filter(switchedOn).length
    if (await attempt(disableAllMods)) toast.success(i18n.global.t('mods.disable_all_done', [count]))
  }

  const uninstall = (mod: InstalledMod): Promise<void> => exclusive(undefined, async () => {
    if (!await attempt(() => uninstallMod(mod.manifest.id))) return
    if (openedId.value === mod.manifest.id) openedId.value = null
    toast.success(i18n.global.t('mods.uninstalled', [mod.manifest.name]))
  })

  async function clearStorage(modId: string): Promise<boolean> {
    const cleared = await attempt(() => clearModStorage(modId))
    if (cleared) toast.success(i18n.global.t('mods.storage_cleared'))
    return cleared
  }

  /** 用户没选地方就算了 */
  async function exportTo(modId: string): Promise<void> {
    await attempt(async () => {
      const name = await exportNameOfMod(modId)
      const { save } = await import('@tauri-apps/plugin-dialog')
      const extension = name.split('.').pop() ?? 'js'
      const path = await save({ defaultPath: name, filters: [{ name: i18n.global.t('mods.page_title'), extensions: [extension] }] })
      if (!path) return
      await exportMod(modId, path)
      toast.success(i18n.global.t('mods.export_done'))
    })
  }

  function signIn(modId: string): void {
    signingInId.value = modId
  }

  function stopSigningIn(): void {
    signingInId.value = null
  }

  return {
    busy, preview, openedId, signingIn, halted, tellFailure, attempt,
    inspect, openPath, chooseFile, checkUpdate, cancelInstall, install,
    setEnabled, setGranted, askAgain, chooseLxMode, chooseHome, chooseQuality, setSynced, logout, openPage, haltsSeen,
    disableAll, uninstall, clearStorage, exportTo, signIn, stopSigningIn,
  }
})
