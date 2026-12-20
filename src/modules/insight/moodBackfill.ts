// 给统计里已有、但本机还没识别过的网易云歌曲补查情绪，例如从 Android 同步来的收听记录
import type { MoodBackfillBatch } from './trackMoodApi'

/** 每批结束后页面刷新一次，也在这时检查要不要停下 */
export const MOOD_BACKFILL_BATCH = 8
/** 一次补查最多询问这么多首，剩下的下次打开统计页再补 */
export const MOOD_BACKFILL_LIMIT = 120
/** 与后端一致：一批里连续失败这么多次，多半是断网或被限流 */
export const MOOD_BACKFILL_MAX_FAILURES = 3

export interface MoodBackfillOptions {
  /** 按收听时长从多到少 */
  keys: () => string[]
  ask: (keys: string[], limit: number) => Promise<MoodBackfillBatch>
  isActive: () => boolean
  onUpdated: () => void
}

export async function runMoodBackfill({ keys, ask, isActive, onUpdated }: MoodBackfillOptions): Promise<void> {
  // 失败多半是暂时的：这一轮不再反复询问，下次打开统计页重新试
  const failed = new Set<string>()
  let asked = 0
  while (isActive() && asked < MOOD_BACKFILL_LIMIT) {
    const pending = keys().filter(key => !failed.has(key))
    if (!pending.length) return
    let batch: MoodBackfillBatch
    try {
      batch = await ask(pending, MOOD_BACKFILL_BATCH)
    } catch (error) {
      // 后端逐首提交，批次失败时前面的歌可能已经写入
      onUpdated()
      throw error
    }
    batch.failedKeys.forEach(key => failed.add(key))
    if (batch.updated > 0) onUpdated()
    if (!batch.asked || !batch.remaining || batch.failedKeys.length >= MOOD_BACKFILL_MAX_FAILURES) return
    asked += batch.asked
  }
}
