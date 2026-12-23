// 浏览器预览里的假推理后端：模型几秒「下载」完，状态按时间变化，卡拉 OK 面板和歌词对齐的每一步都看得到。
// 想看没有推理运行库的安装包，先在控制台 localStorage.setItem('preview:neural', 'unavailable')
import type { Channel } from '@tauri-apps/api/core'
import type { KaraokeMode, KaraokeStatus, VocalTier } from '@/modules/neural/karaoke'
import type { InstallOutcome, InstallProgress, ModelPackage, NeuralSupport } from '@/modules/neural/models'
import type { AlignOutcome, AlignProgress, AlignRequest } from '@/modules/neural/wordAlignment'

const MODELS: Record<ModelPackage, { sizeBytes: number, memoryMb: number | null }> = {
  vocalStandard: { sizeBytes: 26_636_672, memoryMb: 115 },
  vocalUltra: { sizeBytes: 109_215_552, memoryMb: 315 },
  lyricAlignment: { sizeBytes: 8_661_328, memoryMb: null },
}
const STEP_MS = 150
const STEPS = 20

const installed = new Set<ModelPackage>()
const leftovers = new Map<ModelPackage, number>()
const cancelled = new Set<ModelPackage>()
let karaoke = { enabled: false, tier: 'ultra' as VocalTier, mode: 'auto' as KaraokeMode, since: 0 }
let alignment = 0

const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms))

function support(): NeuralSupport {
  return {
    available: localStorage.getItem('preview:neural') !== 'unavailable',
    models: (Object.keys(MODELS) as ModelPackage[]).map(name => ({
      package: name, installed: installed.has(name), downloading: false, ...MODELS[name],
      storedBytes: installed.has(name) ? MODELS[name].sizeBytes : leftovers.get(name) ?? 0,
    })),
  }
}

async function install(name: ModelPackage, onProgress: Channel<InstallProgress>): Promise<InstallOutcome> {
  cancelled.delete(name)
  const totalBytes = MODELS[name].sizeBytes
  for (let step = 1; step <= STEPS; step++) {
    await wait(STEP_MS)
    if (cancelled.has(name)) return { status: 'failed', reason: 'cancelled' }
    const doneBytes = totalBytes * step / STEPS
    leftovers.set(name, doneBytes)
    onProgress.onmessage({ doneBytes, totalBytes })
  }
  installed.add(name)
  return { status: 'installed' }
}

function karaokeStatus(): KaraokeStatus {
  const ready = performance.now() - karaoke.since > 1_500
  const running = karaoke.enabled && ready
  return {
    phase: !karaoke.enabled ? 'off' : ready ? 'active' : 'preparing',
    blocked: null, tier: karaoke.enabled ? karaoke.tier : null, lighter: false,
    threads: running ? 1 : null, speed: running ? (karaoke.tier === 'ultra' ? 5.2 : 41.3) : null,
    bufferedSeconds: running ? 3.4 : 0, memoryMb: running ? MODELS[karaoke.tier === 'ultra' ? 'vocalUltra' : 'vocalStandard'].memoryMb : null,
  }
}

async function align({ lines, recalibrate }: AlignRequest, onProgress: Channel<AlignProgress>): Promise<AlignOutcome> {
  const run = ++alignment
  if (!recalibrate && lines.some(line => line.words.length > 1)) return { status: 'nativeTimes' }
  onProgress.onmessage({ stage: 'needsCopy' })
  for (let step = 0; step <= STEPS; step++) {
    await wait(STEP_MS)
    if (run !== alignment) return { status: 'stopped' }
    onProgress.onmessage({ stage: 'listening', progress: step / STEPS })
  }
  return { status: 'aligned', lines, trustedLines: lines.length - 2, totalLines: lines.length }
}

/** 处理不了的命令返回 undefined */
export function respondNeural(cmd: string, args: Record<string, unknown> = {}): unknown {
  const name = args.package as ModelPackage
  switch (cmd) {
    case 'get_neural_support':
      return support()
    case 'install_neural_model':
      return install(name, args.onProgress as Channel<InstallProgress>)
    case 'cancel_neural_install':
      cancelled.add(name)
      return null
    case 'remove_neural_model':
      installed.delete(name)
      leftovers.delete(name)
      return null
    case 'configure_karaoke':
      karaoke = { ...args.options as Omit<typeof karaoke, 'since'>, since: performance.now() }
      return karaokeStatus()
    case 'get_karaoke_status':
      return karaokeStatus()
    case 'align_lyrics':
      return align(args.request as AlignRequest, args.onProgress as Channel<AlignProgress>)
    case 'offer_alignment_audio':
      return null
    case 'stop_lyric_alignment':
      alignment++
      return null
  }
  return undefined
}
