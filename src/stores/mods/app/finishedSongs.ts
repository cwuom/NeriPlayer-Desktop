// 跟着播放器看每首歌听了多久。没有人要时不要用，它每次进度变化都会算一次
import { watch } from 'vue'
import { FinishedSongs } from '@/modules/mods/app/finished'
import { PlatformPlayReportTracker, type PlatformPlayFinished } from '@/modules/playHistory/platformPlayReportTracker'
import { usePlayerStore } from '@/stores/player'
import type { TrackInfo } from '@/types/track'

const keyOf = ({ id, playlistKey }: TrackInfo): string => `${id}|${playlistKey ?? ''}`

export function watchFinished(tell: (finished: PlatformPlayFinished<TrackInfo>) => void): void {
  const player = usePlayerStore()
  const finished = new FinishedSongs(new PlatformPlayReportTracker<TrackInfo>({ songKey: keyOf, durationMs: song => song.durationMs || 0 }), keyOf)
  watch([() => player.currentTrack, () => player.isPlaying, () => player.positionMs], ([song, playing, positionMs]) => {
    finished.follow(song, playing, positionMs).forEach(tell)
  }, { immediate: true, flush: 'sync' })
}
