import { ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { normalizeTrack, usePlayerStore, type TrackInfo } from '@/stores/player'
import { fetchPlaybackStatTracks } from '@/modules/playback/playbackStatTracks'
import type { TrackStat } from '@/stores/playbackStats'
import { useToastStore } from '@/stores/toast'

function isFilesystemPath(value: string): boolean {
  return /^[a-zA-Z]:[\\/]/.test(value) || value.startsWith('/') || value.startsWith('\\\\')
}

// 本地歌曲要有本机文件路径才能播放；其他设备同步来的 content:// 等地址在桌面端打不开
function isPlayable(track: TrackInfo): boolean {
  return track.source !== 'local' || isFilesystemPath(track.audioUrl)
}

/// 统计记录的身份由后端按同步模型还原（Android 同步来的是裸 id + 平台标记），统计页与热点歌单共用
export function useStatTrackPlayback() {
  const player = usePlayerStore()
  const toast = useToastStore()
  const { t } = useI18n()
  const startingIdentity = ref('')

  /// 同步来的统计 id 和本机曲目 id 形态不同，同时比对同步身份键
  function isCurrent(item: TrackStat): boolean {
    const current = player.currentTrack
    return !!current && (current.id === item.id || current.playlistKey === item.identityKey)
  }

  /** 按统计记录还原可播放的曲目；还原不了时提示原因并返回 null */
  async function resolveStatTrack(item: TrackStat): Promise<TrackInfo | null> {
    if (startingIdentity.value) return null
    startingIdentity.value = item.identityKey
    try {
      const [raw] = await fetchPlaybackStatTracks([item.identityKey])
      const selected = raw ? normalizeTrack(raw) : null
      if (!selected || !isPlayable(selected)) {
        toast.show(t(selected?.source === 'local' ? 'stats.local_file_unavailable' : 'stats.track_unavailable'), 'info')
        return null
      }
      return selected
    } catch (error) {
      toast.error(String(error))
      return null
    } finally {
      startingIdentity.value = ''
    }
  }

  function playResolved(track: TrackInfo) {
    player.playAll([track], track.id, track.playlistKey)
  }

  /// 对齐 Android 统计页（onSongClick(listOf(stat.toSongItem()), 0)）：只播点中的这一首
  async function playStat(item: TrackStat) {
    const track = await resolveStatTrack(item)
    if (track) playResolved(track)
  }

  /// 对齐 Android 热点歌单（onSongClick(songs, index)）：整张列表入队，从点中的那首开始；还原不了的曲目跳过
  async function playStatList(items: TrackStat[], start?: TrackStat) {
    if (startingIdentity.value || items.length === 0) return
    const first = start ?? items[0]
    startingIdentity.value = first.identityKey
    // 还原整张列表要等后端；这期间用户若已从别处换了歌，回来再整体替换队列会打断他的选择
    const selectionBefore = player.currentTrack?.id ?? ''
    try {
      const raws = await fetchPlaybackStatTracks(items.map(item => item.identityKey))
      if ((player.currentTrack?.id ?? '') !== selectionBefore) return
      const resolved = items.map((item, index) => {
        const raw = raws[index]
        const track = raw ? normalizeTrack(raw) : null
        return track && isPlayable(track) ? { item, track } : null
      }).filter((entry): entry is { item: TrackStat, track: TrackInfo } => entry !== null)
      if (resolved.length === 0) {
        toast.show(t('stats.track_unavailable'), 'info')
        return
      }
      const startTrack = (resolved.find(entry => entry.item.identityKey === first.identityKey) ?? resolved[0]).track
      player.playAll(resolved.map(entry => entry.track), startTrack.id, startTrack.playlistKey)
    } catch (error) {
      toast.error(String(error))
    } finally {
      startingIdentity.value = ''
    }
  }

  return { startingIdentity, isCurrent, resolveStatTrack, playResolved, playStat, playStatList }
}
