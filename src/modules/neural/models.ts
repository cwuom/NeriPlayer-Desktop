// 设备端模型的下载、导入与删除（后端 commands/neural_cmd）
import { Channel, invoke } from '@tauri-apps/api/core'
import type { VocalTier } from './karaoke'

export type ModelPackage = 'vocalStandard' | 'vocalUltra' | 'lyricAlignment'

export function vocalPackage(tier: VocalTier): ModelPackage {
  return tier === 'ultra' ? 'vocalUltra' : 'vocalStandard'
}

export interface ModelInfo {
  package: ModelPackage
  installed: boolean
  downloading: boolean
  sizeBytes: number
  /** 已经占用的空间；没装好时是上次没下完的部分 */
  storedBytes: number
  /** 运行时大约占用的内存 */
  memoryMb: number | null
}

export interface NeuralSupport {
  /** 安装包带着推理运行库；自己编译的版本可能没有 */
  available: boolean
  models: ModelInfo[]
}

export type InstallFailure =
  | 'cancelled' | 'network' | 'notPublished' | 'corrupted' | 'storage' | 'unrecognized'

export type InstallOutcome =
  | { status: 'installed' }
  | { status: 'busy' }
  | { status: 'failed', reason: InstallFailure }

export interface InstallProgress {
  doneBytes: number
  totalBytes: number
}

const FAILURE_KEYS: Record<InstallFailure, string> = {
  cancelled: 'neural_model.failed_network',
  network: 'neural_model.failed_network',
  notPublished: 'neural_model.failed_not_published',
  corrupted: 'neural_model.failed_corrupted',
  storage: 'neural_model.failed_storage',
  unrecognized: 'neural_model.failed_unrecognized',
}

export function installFailureKey(reason: InstallFailure): string {
  return FAILURE_KEYS[reason] ?? 'neural_model.failed_network'
}

export function getNeuralSupport() {
  return invoke<NeuralSupport>('get_neural_support')
}

export function installNeuralModel(modelPackage: ModelPackage, onProgress: (progress: InstallProgress) => void) {
  return invoke<InstallOutcome>('install_neural_model', {
    package: modelPackage, onProgress: new Channel<InstallProgress>(onProgress),
  })
}

export function cancelNeuralInstall(modelPackage: ModelPackage) {
  return invoke<void>('cancel_neural_install', { package: modelPackage })
}

/** 认内容不认文件名，一次可以选多个 */
export function importNeuralModels(paths: string[]) {
  return invoke<InstallOutcome>('import_neural_models', { paths })
}

export function removeNeuralModel(modelPackage: ModelPackage) {
  return invoke<void>('remove_neural_model', { package: modelPackage })
}
