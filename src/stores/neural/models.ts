// 设备端模型：装好没有、下载到哪里。卡拉 OK 面板、歌词设置和设置页看到的是同一份
import { defineStore } from 'pinia'
import { ref, shallowRef } from 'vue'
import { open as openFiles } from '@tauri-apps/plugin-dialog'
import {
  cancelNeuralInstall, getNeuralSupport, importNeuralModels, installNeuralModel, removeNeuralModel,
  type InstallFailure, type InstallOutcome, type ModelInfo, type ModelPackage, type NeuralSupport,
} from '@/modules/neural/models'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const log = createLogger('neural')

/** 页面重建后不再收得到下载进度，隔一会儿问一次装好没有 */
const ORPHAN_POLL_MS = 2_000

export type InstallState =
  | { phase: 'idle' }
  /** `totalBytes` 为 0 时还没连上 */
  | { phase: 'downloading', doneBytes: number, totalBytes: number }
  | { phase: 'importing' }
  | { phase: 'failed', reason: InstallFailure }

const IDLE: InstallState = { phase: 'idle' }

export const useNeuralModelsStore = defineStore('neuralModels', () => {
  const support = shallowRef<NeuralSupport | null>(null)
  const installs = ref<Partial<Record<ModelPackage, InstallState>>>({})
  const orphaned: ModelPackage[] = []
  let orphanTimer: ReturnType<typeof setTimeout> | null = null

  function setInstall(modelPackage: ModelPackage, state: InstallState) {
    installs.value = { ...installs.value, [modelPackage]: state }
  }

  function installOf(modelPackage: ModelPackage): InstallState {
    return installs.value[modelPackage] ?? IDLE
  }

  function modelOf(modelPackage: ModelPackage): ModelInfo | undefined {
    return support.value?.models.find(model => model.package === modelPackage)
  }

  function isInstalled(modelPackage: ModelPackage): boolean {
    return modelOf(modelPackage)?.installed ?? false
  }

  function installedCount(): number {
    return (support.value?.models ?? []).filter(model => model.installed).length
  }

  /** 上次没下完，留着接着下的部分还占着空间 */
  function hasLeftovers(modelPackage: ModelPackage): boolean {
    const model = modelOf(modelPackage)
    return !!model && !model.installed && model.storedBytes > 0
  }

  function isBusy(modelPackage: ModelPackage): boolean {
    const { phase } = installOf(modelPackage)
    return phase === 'downloading' || phase === 'importing'
  }

  /** 上一个页面留下的下载还在后端继续，进度看不到，只等它结束 */
  function followOrphans(models: ModelInfo[]) {
    if (orphanTimer !== null) clearTimeout(orphanTimer)
    orphanTimer = null
    const orphans = models.filter(model => model.downloading && !isBusy(model.package))
    for (const model of orphans) setInstall(model.package, { phase: 'downloading', doneBytes: 0, totalBytes: 0 })
    orphaned.push(...orphans.map(model => model.package))
    for (const modelPackage of [...orphaned]) {
      if (models.some(model => model.package === modelPackage && model.downloading)) continue
      orphaned.splice(orphaned.indexOf(modelPackage), 1)
      setInstall(modelPackage, IDLE)
    }
    if (orphaned.length) orphanTimer = setTimeout(() => void refresh(), ORPHAN_POLL_MS)
  }

  async function refresh() {
    try {
      const next = await getNeuralSupport()
      support.value = next
      followOrphans(next.models)
    } catch (error) {
      log.warn('model state unavailable:', summarizeLogError(error))
    }
  }

  async function run(modelPackage: ModelPackage, work: () => Promise<InstallOutcome>): Promise<boolean> {
    let outcome: InstallOutcome
    try {
      outcome = await work()
    } catch (error) {
      log.warn('model not installed:', summarizeLogError(error))
      outcome = { status: 'failed', reason: 'storage' }
    }
    await refresh()
    const failed = outcome.status === 'failed' && outcome.reason !== 'cancelled'
    setInstall(modelPackage, failed ? { phase: 'failed', reason: (outcome as { reason: InstallFailure }).reason } : IDLE)
    return isInstalled(modelPackage)
  }

  /** 返回装好没有；取消不算失败 */
  async function install(modelPackage: ModelPackage): Promise<boolean> {
    if (isBusy(modelPackage)) return false
    setInstall(modelPackage, { phase: 'downloading', doneBytes: 0, totalBytes: 0 })
    return run(modelPackage, () => installNeuralModel(modelPackage, progress => {
      if (installOf(modelPackage).phase === 'downloading') setInstall(modelPackage, { phase: 'downloading', ...progress })
    }))
  }

  function cancel(modelPackage: ModelPackage) {
    void cancelNeuralInstall(modelPackage).catch(error => log.warn('download not cancelled:', summarizeLogError(error)))
  }

  /** 选文件安装；`title` 是文件选择器的标题 */
  async function importFrom(modelPackage: ModelPackage, title: string): Promise<boolean> {
    if (isBusy(modelPackage)) return false
    const picked = await openFiles({ title, multiple: true, directory: false }).catch(() => null)
    const paths = typeof picked === 'string' ? [picked] : picked
    if (!paths?.length) return false
    setInstall(modelPackage, { phase: 'importing' })
    return run(modelPackage, async () => {
      const before = installedCount()
      const outcome = await importNeuralModels(paths)
      if (outcome.status !== 'installed') return outcome
      await refresh()
      // 认得出的文件都存下了，但是一组也没凑齐，或者这一组还缺几个
      const isComplete = isInstalled(modelPackage) || (installedCount() > before && !hasLeftovers(modelPackage))
      return isComplete ? outcome : { status: 'failed', reason: 'unrecognized' }
    })
  }

  /** 返回删掉没有 */
  async function remove(modelPackage: ModelPackage): Promise<boolean> {
    try {
      await removeNeuralModel(modelPackage)
      setInstall(modelPackage, IDLE)
    } catch (error) {
      log.warn('model not removed:', summarizeLogError(error))
      setInstall(modelPackage, { phase: 'failed', reason: 'storage' })
    }
    await refresh()
    return !isInstalled(modelPackage)
  }

  void refresh()

  return { support, installOf, modelOf, isInstalled, hasLeftovers, isBusy, refresh, install, cancel, importFrom, remove }
})
