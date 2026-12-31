import i18n from '@/i18n'
import type { DislikeEntry } from '@/modules/netease/dislikedArtists'
import type { DislikeFilterResult } from '@/modules/netease/dislikeRules'
import { useToastStore } from '@/stores/toast'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { useDislikesStore } from './dislikes'

const log = createLogger('dislikes')

function tellReleased(entry: DislikeEntry, track: TrackInfo) {
  const text = entry.kind === 'SONG' ? 'player.heartbeat_dislike_song_released' : 'player.heartbeat_dislike_artist_released'
  useToastStore().show(i18n.global.t(text, {
    artist: entry.title?.trim() || track.artist, count: entry.suppressCount, song: track.title,
  }))
}

/** 每个放行的条目由哪首歌说出来：用上的歌里第一首归它管的 */
function firstReleased(
  released: DislikeFilterResult<TrackInfo>['released'], used: readonly TrackInfo[],
): Map<DislikeEntry, TrackInfo> {
  const back = new Map<DislikeEntry, TrackInfo>()
  for (const track of used) {
    const entry = released.get(track)
    if (entry && !back.has(entry)) back.set(entry, track)
  }
  return back
}

/**
 * 手机上可以给歌曲和歌手设「跳过 N 次」：一批歌用上了才算一次跳过，`used` 是真正用上的，被丢弃的批次不用调用。
 * 次数用完后第一次放行时说一声，免得用户以为屏蔽失效了
 */
export async function recordDislikeOutcome(
  { rejected, released }: Pick<DislikeFilterResult<TrackInfo>, 'rejected' | 'released'>, used: readonly TrackInfo[],
) {
  const back = firstReleased(released, used)
  if (rejected.length === 0 && back.size === 0) return
  try {
    const announced = await useDislikesStore().recordOutcome(rejected, [...back.keys()])
    for (const entry of announced) {
      const track = [...back].find(([{ kind, key }]) => kind === entry.kind && key === entry.key)?.[1]
      if (track) tellReleased(entry, track)
    }
  } catch (error) {
    log.warn('record skips failed:', error)
  }
}
