// 播放器和队列里发生的事说给模组听。不转发进度：每秒几次的消息会让模组一直醒着
import { onScopeDispose, watch } from 'vue'
import { errorReason } from '@/modules/mods/app/signals'
import { emitHook } from '@/modules/mods/hooks'
import { usePlayerStore } from '@/stores/player'
import { shareSong } from '../../songs'
import { watchFinished } from '../finishedSongs'
import { afterQuiet, whileWanted } from '../follow'
import { watchPlayer } from '../gates'
import { limitReport, playerState } from '../player'

const QUEUE_QUIET_MS = 300

function tellTracks(): void {
  const player = usePlayerStore()
  watch(() => player.currentTrack?.id, (_, before) => {
    // 打开应用时恢复的上一首还没有开始放，不为它启动模组
    if (!before && !player.isPlaying && !player.isLoadingAudio) return
    emitHook('player.track', () => playerState(0))
  })
}

const tellFinished = (): void => watchFinished(({ song, listenedMs, completed }) =>
  emitHook('player.finished', () => ({ song: shareSong(song), playedMs: Math.round(listenedMs), completed })))

/** 改速度时播放器也会让歌词重新对一次位置，那不是拖动 */
function tellSeeks(): void {
  const player = usePlayerStore()
  watch([() => player.lastSeekCommand, () => player.playbackSpeed], ([command, speed], [before, speedBefore]) => {
    const { currentTrack: song } = player
    if (!song || command.seq === before.seq || speed !== speedBefore || command.source !== 'local' || command.fromPlaybackStart) return
    emitHook('player.seeked', { song: shareSong(song), positionMs: Math.round(command.positionMs) })
  })
}

function tellQueue(): void {
  const player = usePlayerStore()
  const tell = afterQuiet(QUEUE_QUIET_MS, () => emitHook('queue.changed', { size: player.queue.length, index: player.queueIndex }))
  watch([() => player.queue, () => player.queue.length], tell.go)
}

/** 状态里看不出来的几件事 */
function tellMoments(): void {
  watchPlayer({
    failed: (song, reason, _, limit) => emitHook('player.error', () => ({
      song: shareSong(song), ...limitReport(limit ?? { kind: 'refused', reason: errorReason(reason), message: null, preview: null }),
    })),
    completed: (song, durationMs) => emitHook('player.completed', () => ({ song: shareSong(song), durationMs: Math.round(durationMs) })),
    downloaded: song => emitHook('download.finished', () => ({ song: shareSong(song) })),
  })
  onScopeDispose(() => watchPlayer(null))
}

export function tellPlayerEvents(): void {
  whileWanted(['player.track'], tellTracks)
  whileWanted(['player.state'], () => {
    const player = usePlayerStore()
    watch(() => player.isPlaying, () => emitHook('player.state', () => playerState()))
  })
  whileWanted(['player.finished'], tellFinished)
  whileWanted(['player.seeked'], tellSeeks)
  whileWanted(['queue.changed'], tellQueue)
  whileWanted(['player.error', 'player.completed', 'download.finished'], tellMoments)
}
