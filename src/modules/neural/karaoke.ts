// 卡拉 OK 的设置、预设和后端命令（对齐 Android KaraokeSettings.kt）
import { invoke } from '@tauri-apps/api/core'

/** 1 是原始响度 */
export const KARAOKE_LEVEL_UNITY = 1
export const KARAOKE_LEVEL_MAX = 1.5
export const KARAOKE_LEVEL_STEP = 0.01

export const VOCAL_TIERS = ['standard', 'ultra'] as const
export type VocalTier = typeof VOCAL_TIERS[number]
/** 电脑的性能一般够用，默认用分离得最干净的 */
const DEFAULT_TIER: VocalTier = 'ultra'

export const KARAOKE_MODES = ['auto', 'efficient', 'balanced', 'quality'] as const
export type KaraokeMode = typeof KARAOKE_MODES[number]

export interface KaraokeLevels {
  vocalLevel: number
  accompanimentLevel: number
}

export interface KaraokeSettings extends KaraokeLevels {
  tier: VocalTier
  mode: KaraokeMode
}

export const KARAOKE_PRESETS = [
  { id: 'accompaniment', vocalLevel: 0, accompanimentLevel: 1 },
  { id: 'guide', vocalLevel: 0.3, accompanimentLevel: 1 },
  { id: 'vocals', vocalLevel: 1, accompanimentLevel: 0 },
  { id: 'original', vocalLevel: 1, accompanimentLevel: 1 },
] as const
export type KaraokePresetId = typeof KARAOKE_PRESETS[number]['id']

function level(value: unknown, fallback: number): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return fallback
  return Math.round(Math.min(KARAOKE_LEVEL_MAX, Math.max(0, value)) * 100) / 100
}

export function normalizeKaraokeSettings(value: unknown): KaraokeSettings {
  const source = value && typeof value === 'object' ? value as Partial<KaraokeSettings> : {}
  return {
    vocalLevel: level(source.vocalLevel, 0),
    accompanimentLevel: level(source.accompanimentLevel, KARAOKE_LEVEL_UNITY),
    tier: VOCAL_TIERS.includes(source.tier as VocalTier) ? source.tier as VocalTier : DEFAULT_TIER,
    mode: KARAOKE_MODES.includes(source.mode as KaraokeMode) ? source.mode as KaraokeMode : 'auto',
  }
}

/** 两路都是原始响度时与原曲完全相同，不需要分离 */
export function isOriginalMix(levels: KaraokeLevels): boolean {
  return levels.vocalLevel === KARAOKE_LEVEL_UNITY && levels.accompanimentLevel === KARAOKE_LEVEL_UNITY
}

export function karaokePresetOf(levels: KaraokeLevels): KaraokePresetId | null {
  return KARAOKE_PRESETS.find(preset =>
    preset.vocalLevel === levels.vocalLevel && preset.accompanimentLevel === levels.accompanimentLevel)?.id ?? null
}

export type KaraokePhase = 'off' | 'idle' | 'preparing' | 'active' | 'catchingUp' | 'blocked'
export type KaraokeBlock = 'notInstalled' | 'format' | 'loadFailed'

/** 后端 KaraokeStatus */
export interface KaraokeStatus {
  phase: KaraokePhase
  blocked: KaraokeBlock | null
  /** 正在用的模型；与选中的不同时看 `lighter` */
  tier: VocalTier | null
  /** 这台设备跟不上选中的模型，换用了较轻的 */
  lighter: boolean
  threads: number | null
  /** 几倍实时 */
  speed: number | null
  bufferedSeconds: number
  memoryMb: number | null
}

const BLOCKED_KEYS: Record<string, string> = {
  notInstalled: 'karaoke.blocked_not_installed', format: 'karaoke.blocked_format',
}

/** 开关下面那行状态对应的文案键 */
export function karaokeStatusKey(enabled: boolean, levels: KaraokeLevels, status: KaraokeStatus | null): string {
  if (!enabled) return 'karaoke.status_off'
  if (isOriginalMix(levels)) return 'karaoke.status_original'
  switch (status?.phase) {
    case 'blocked': return BLOCKED_KEYS[status.blocked ?? ''] ?? 'karaoke.blocked_load_failed'
    case 'preparing': return 'karaoke.status_preparing'
    case 'catchingUp': return status.tier === 'ultra' ? 'karaoke.status_try_standard' : 'karaoke.status_catching_up'
    default: return 'karaoke.status_mix'
  }
}

/** 播放途中可以随时打开或关掉，不用重新起播 */
export function configureKaraoke(options: { enabled: boolean, tier: VocalTier, mode: KaraokeMode }) {
  return invoke<KaraokeStatus>('configure_karaoke', { options })
}

export function setKaraokeLevels(levels: KaraokeLevels) {
  return invoke<void>('set_karaoke_levels', {
    vocals: levels.vocalLevel, accompaniment: levels.accompanimentLevel,
  })
}

export function getKaraokeStatus() {
  return invoke<KaraokeStatus>('get_karaoke_status')
}
