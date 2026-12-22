// 网易云「私人漫游」的模式表（对齐 Android NeteaseRoamingModes）

export type RoamingGroup = 'mode' | 'scene' | 'mood' | 'genre' | 'language'

export interface RoamingMode {
  /** 模式的唯一标识，也是文案键 roaming.modes.<id> 的后缀 */
  id: string
  group: RoamingGroup
  mode: string
  subMode: string | null
}

const SCENE_MODE = 'SCENE_RCMD'

/** 推荐策略：直接用作 mode，没有子模式 */
const STRATEGY_IDS = ['DEFAULT', 'FAMILIAR', 'EXPLORE'] as const

/** 其余模式都是 SCENE_RCMD 加子模式。ORIGINAL_MUSICIAL、FRANCH 是服务端的原始取值，不能改成正确拼写 */
const SCENE_IDS = {
  scene: ['EXERCISE', 'FOCUS', 'SLEEP_HELP', 'COMMUTE', 'TAKE_SHOWER', 'COFFEE_SHOP', 'RAINY', 'GAMES', 'DANCE'],
  mood: ['NIGHT_EMO', 'RELAX', 'CHEERFUL', 'LYRICAL', 'CURE', 'SWEET', 'INSPIRATIONAL'],
  genre: [
    'RHYTHM_BLUES', 'RAP', 'ELECTRONIC', 'ROCK', 'FOLK', 'GUOFENG', 'LIGHT', 'JAZZ', 'GUDIAN', 'BLUE', 'PUNK',
    'LATIN', 'COUNTRY', 'K_POP', 'ACG', 'MANYAO', 'JINGDIAN', 'ORIGINAL_MUSICIAL', 'MUSICAL', 'YINGSHI',
  ],
  language: ['CHINESE', 'ENGLISH', 'YUEYU', 'JAPANESE', 'FRANCH', 'GLOBAL'],
} as const

export const ROAMING_SCENE_GROUPS = ['scene', 'mood', 'genre', 'language'] as const

export const ROAMING_MODES: readonly RoamingMode[] = [
  ...STRATEGY_IDS.map(id => ({ id, group: 'mode' as const, mode: id, subMode: null })),
  ...ROAMING_SCENE_GROUPS.flatMap(group =>
    SCENE_IDS[group].map(id => ({ id, group, mode: SCENE_MODE, subMode: id }))),
]

const MODES_BY_ID = new Map(ROAMING_MODES.map(mode => [mode.id, mode]))

export function roamingModeById(id: string): RoamingMode | null {
  return MODES_BY_ID.get(id) ?? null
}

export function roamingModesOf(group: RoamingGroup): RoamingMode[] {
  return ROAMING_MODES.filter(mode => mode.group === group)
}

export const DEFAULT_ROAMING_MODE = MODES_BY_ID.get('DEFAULT')!

/** 首页卡片上直接露出的模式，其余的进「全部场景」里选 */
export const FEATURED_ROAMING_MODES: readonly RoamingMode[] = [
  'DEFAULT', 'FAMILIAR', 'EXPLORE', 'NIGHT_EMO', 'RELAX', 'FOCUS', 'SLEEP_HELP', 'EXERCISE', 'CURE', 'RAINY',
].map(id => MODES_BY_ID.get(id)!)

export function roamingModeTitleKey(mode: RoamingMode): string {
  return `roaming.modes.${mode.id}`
}
