// 把模组文件拖进设置页。只有拖进来的里面有能装的才亮提示，松手以后交给确认页
import { droppedMod } from './overview'

export type FileDragEvent =
  | { type: 'enter' | 'drop', paths: string[] }
  | { type: 'over' }
  | { type: 'leave' }

export interface ModDrop {
  path: string | null
  /** 松了手，但里面没有能装的 */
  unsupported: boolean
}

const NOTHING: ModDrop = { path: null, unsupported: false }

export class ModDropTracker {
  active = false

  constructor(private readonly enabled: () => boolean) {}

  handle(event: FileDragEvent): ModDrop {
    if (event.type === 'over') return NOTHING
    this.active = event.type === 'enter' && this.enabled() && droppedMod(event.paths) !== null
    if (event.type !== 'drop' || !event.paths.length || !this.enabled()) return NOTHING
    const path = droppedMod(event.paths)
    return { path, unsupported: path === null }
  }
}
