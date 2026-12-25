// 模组声明的设置项怎么填。控件由应用来画，这里只管数值
import type { ModSetting, ModSettings, ModSettingValue } from '../types'

/** 没有步长时按范围分成这么多份 */
const FREE_STEPS = 10_000
const MAX_DIGITS = 12
export const MAX_TEXT_CHARS = 2_000
/** 选项不多时排成一行小按钮，多了用下拉框 */
export const MAX_CHOICE_CHIPS = 6

function digitsAfterPoint(value: number): number {
  const [plain, exponent = '0'] = String(value).split('e')
  return Math.max(0, (plain.split('.')[1]?.length ?? 0) - Number(exponent))
}

/** 小数位跟着步长走；没有步长时按范围的大小定，范围再窄也能分得开 */
function sliderDigits({ min, max, step }: ModSetting): number {
  const digits = step > 0
    ? Math.max(digitsAfterPoint(step), digitsAfterPoint(min))
    : 4 - Math.floor(Math.log10(max - min))
  return Number.isFinite(digits) ? Math.min(MAX_DIGITS, Math.max(0, digits)) : 0
}

export const sliderStep = ({ min, max, step }: ModSetting): number => (step > 0 ? step : (max - min) / FREE_STEPS || 1)

/** 按步长取整，不把 0.30000001 这样的数交给模组 */
export function sliderValue(setting: ModSetting, value: number): number {
  const { min, max, step } = setting
  const stepped = step > 0 ? min + Math.round((value - min) / step) * step : value
  return Math.min(max, Math.max(min, Number(stepped.toFixed(sliderDigits(setting)))))
}

/** 存着的值可能是旧版本留下的，类型对不上时用默认的 */
export function settingValue(setting: ModSetting, values: ModSettings): ModSettingValue {
  const value = values[setting.key] ?? setting.default
  switch (setting.type) {
    case 'switch': return value === true
    case 'slider': return typeof value === 'number' ? sliderValue(setting, value) : setting.min
    default: return value === undefined ? '' : String(value)
  }
}

export interface ModSettingsPort {
  load(): Promise<ModSettings>
  save(key: string, value: ModSettingValue): Promise<void>
}

/** 改了马上显示，没存成的退回原来的样子 */
export class ModSettingsDraft {
  private shown: ModSettings = {}
  private saved: ModSettings = {}
  /** 每一项最后是第几次改的，存着的时候又改了就以新的为准 */
  private readonly turns = new Map<string, number>()
  private turn = 0

  constructor(private readonly port: ModSettingsPort, private readonly show: (values: ModSettings) => void) {}

  /** 读的工夫里用户又拨动了某一项时，以刚拨的为准 */
  async load(): Promise<void> {
    const values = await this.port.load()
    this.saved = values
    const pending = Object.entries(this.shown).filter(([key]) => this.turns.has(key))
    this.update({ ...values, ...Object.fromEntries(pending) })
  }

  /** 没存成时退回去，并且照样抛出 */
  async set(key: string, value: ModSettingValue): Promise<void> {
    const mine = ++this.turn
    this.turns.set(key, mine)
    this.update({ ...this.shown, [key]: value })
    try {
      await this.port.save(key, value)
      this.saved = { ...this.saved, [key]: value }
    } catch (error) {
      if (this.turns.get(key) === mine) this.restore(key)
      throw error
    } finally {
      if (this.turns.get(key) === mine) this.turns.delete(key)
    }
  }

  private restore(key: string): void {
    const { [key]: _dropped, ...rest } = this.shown
    this.update(key in this.saved ? { ...rest, [key]: this.saved[key] } : rest)
  }

  private update(values: ModSettings): void {
    this.shown = values
    this.show(values)
  }
}
