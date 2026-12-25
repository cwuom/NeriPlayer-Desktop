import { SongRefused } from './answers'
import type { ModLevel } from './levels'
import { NoAddress, PlaylistOnly } from './stream'

/** 往下试的档位不超过这么多，也不超过这么久 */
const MAX_STEPS = 5
const STEP_MS = 20_000

/** 模组没有给地址，或者说了为什么不给。别的错误换一档也没有用 */
const isRefused = (error: unknown): boolean => error instanceof SongRefused || error instanceof NoAddress

/** 只有模组说这一档没有时才接着试 */
function tryLower(error: unknown): boolean {
  if (error instanceof SongRefused) return error.tryLower
  return error instanceof NoAddress && !(error instanceof PlaylistOnly)
}

/** 从想要的档位往下试。都没有时报第一次的原因，那是用户想要的那一档 */
export async function steppingDown<T>(
  levels: readonly ModLevel[], ask: (level: ModLevel) => Promise<T>, now: () => number = Date.now,
): Promise<T> {
  const started = now()
  let first: unknown = null
  for (const level of levels.slice(0, MAX_STEPS)) {
    try {
      return await ask(level)
    } catch (error) {
      if (!isRefused(error)) throw error
      first ??= error
      // 每一档都答得很慢时，听歌的人等不了这么久
      if (!tryLower(error) || now() - started >= STEP_MS) break
    }
  }
  throw first ?? new NoAddress()
}
