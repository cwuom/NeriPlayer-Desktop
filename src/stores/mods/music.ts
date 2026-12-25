// 模组的音源、播放地址、洛雪源和歌词
import { watch } from 'vue'
import { setHookSubscribers } from '@/modules/mods/hooks'
import { modSongRefOf } from '@/modules/mods/songRef'
import { setModLyrics } from '@/modules/lyrics/modLyrics'
import { setModAudioPort } from '@/modules/playback/mods/modAudio'
import { usePlayerStore } from '@/stores/player'
import { useModsStore } from './index'
import { modLyricsPort } from './lyrics'
import { modAudioPort } from './streams'

/** 正在放的和下一首是谁的，谁就一直留着，切歌和换地址时不用等它重新启动 */
function keepPlayingMods(): () => void {
  const mods = useModsStore()
  const player = usePlayerStore()
  const owners = (): string => {
    if (!mods.running.length) return ''
    const songs = [player.currentTrack, player.upcomingTrack()]
    return songs.map(song => modSongRefOf(song)?.modId).filter(Boolean).join('\n')
  }
  return watch(owners, ids => mods.setBusy('playing', ids ? ids.split('\n') : []), { immediate: true })
}

/** 主窗口打开时调用一次，返回的函数用来收走 */
export function installModMusic(): () => void {
  const mods = useModsStore()
  setHookSubscribers(() => mods.running)
  setModAudioPort(modAudioPort)
  setModLyrics(modLyricsPort)
  const stop = keepPlayingMods()
  return () => {
    stop()
    setModAudioPort(null)
    setModLyrics(null)
    setHookSubscribers(() => [])
  }
}
