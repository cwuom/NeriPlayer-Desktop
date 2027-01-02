// 当前曲目的歌词：正在播放页与桌面歌词读的是同一份（同一来源、同一时间轴），
// 默认偏移按这份歌词记下的来源算，两边的偏移也就一致。
// 只在有界面用到时才取词：正在播放页、桌面歌词各自 acquire，都 release 后换歌不再联网
import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { usePlayerStore, type LyricLine, type TrackInfo } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { biliSubtitlePreferences, biliSubtitleTarget } from '@/modules/lyrics/biliSubtitle'
import { isGuessedLyricSource, rememberAutoSearchTitle } from '@/modules/lyrics/autoLyricConfirm'
import { biliSubtitleRevision, loadBiliSubtitleLyrics, type BiliSubtitleLyrics } from '@/modules/lyrics/biliSubtitleLoader'
import { getCachedLyrics, saveCachedLyrics } from '@/modules/lyrics/lyricsCache'
import { hasWordTimedLyrics, loadLyricsSingleFlight } from '@/modules/lyrics/lyricsRequest'
import {
  mapBackendLyrics,
  filterLyricCreditMetadataLines,
  materializeStoredLyrics,
  mergeParsedLyricsWithRomanization,
  mergeWordTimedLyricsWithBaseline,
  resolveKnownNeteaseLyricSongId,
  resolveStoredLyricStateFromPayload,
  shouldBackfillNeteaseRomanization,
} from '@/modules/lyrics/lyricsFormat'
import { normalizeLyricSource, readSyncedLyricSource } from '@/modules/lyrics/lyricOffset'
import {
  fetchAutomaticLyrics,
  fetchNeteaseRomanization,
  fetchPreferredSourceLyrics,
  fetchWordTimedLyrics,
  preferredLyricMatchSource,
} from '@/modules/lyrics/lyricsFetch'
import { lyricSourceOf, rememberLyricSource } from '@/modules/lyrics/lyricSource'
import { kugouSecondaryLyricNeeds, mergeKugouSecondaryLyrics, supplementKugouLyrics } from '@/modules/lyrics/lyricsSupplement'
import { getPlaybackSourceKind } from '@/modules/playback/playbackSource'
import { playbackSessionTrackKey } from '@/modules/playback/playbackRequest'
import { SERVER_SOURCE, isServerTrack } from '@/modules/server/serverSong'
import { modLyrics } from '@/modules/lyrics/modLyrics'
import { MOD_SOURCE } from '@/modules/mods/songRef'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const log = createLogger('lyrics')

/** 逐字升级、副轨补全返回时，歌词还是不是发起时那首歌（时长常在起播后才补上，不参与比较） */
function sameSong(left: TrackInfo | null | undefined, right: TrackInfo | null | undefined): boolean {
  return !!left && !!right && left.id === right.id && left.title === right.title && left.artist === right.artist
}

export const useCurrentLyricsStore = defineStore('currentLyrics', () => {
  const player = usePlayerStore()
  const settings = useSettingsStore()
  const lines = shallowRef<LyricLine[]>([])
  const loading = ref(false)
  /** 正在取词，比 `loading` 早：查缓存的时候界面还不用显示在加载 */
  const pending = ref(false)
  /** 已经有歌词可看，但逐字、译文或模组的改动还在路上的任务数，只算当前这次取词的 */
  const improvements = ref(0)
  const improving = computed(() => improvements.value > 0)
  const subtitle = shallowRef<BiliSubtitleLyrics | null>(null)
  /** 当前歌词是按歌名自动搜来的（含缓存的自动结果），而不是同步、本地、编辑或字幕；界面据此请用户核对 */
  const autoMatched = ref(false)
  /** 按歌声算出的逐字时间，叠在 source 这份歌词上；歌词一换就不再适用，也不写进歌词缓存 */
  const wordTimed = shallowRef<{ source: LyricLine[], lines: LyricLine[] } | null>(null)
  /** 模组改过的歌词，叠在 source 这份上，同样不写进缓存 */
  const modded = shallowRef<{ source: LyricLine[], lines: LyricLine[] } | null>(null)
  let consumers = 0
  const inUse = ref(false)
  let request = 0
  /** 已经按哪首歌、哪套歌词设置取过；没有界面时换歌只清空，下次 acquire 再取 */
  let loadedKey: string | null = null

  /** 作废进行中的取词和后台补全，返回新的编号 */
  function nextRequest(): number {
    improvements.value = 0
    return ++request
  }

  /** 登记一项后台补全；换歌或编辑后才结束的不再算数 */
  async function improve(id: number, task: Promise<unknown>) {
    if (id !== request) return
    improvements.value++
    try {
      await task
    } finally {
      if (id === request) improvements.value--
    }
  }

  /** Persist nonempty music lyrics; the cache layer excludes session-bound CC subtitles. */
  function cache(track: TrackInfo | null | undefined, value: LyricLine[]) {
    if (!track || value.length === 0) return
    void saveCachedLyrics(track, value).catch(error => log.warn('lyrics not cached:', summarizeLogError(error)))
  }

  /** Use playback's matching download before the queue URL when looking for Bilibili and server sidecars. */
  function localAudioPath(track: TrackInfo | null | undefined): string | null {
    if (!track || !(biliSubtitleTarget(track) || isServerTrack(track))) return null
    const path = player.downloadedTrackForPlayback(track)?.filePath || track.audioUrl
    return path && !/^https?:\/\//i.test(path) ? path : null
  }

  /** Identify the playback entry and subtitle preferences whose results are currently valid. */
  function loadKey(): string {
    const track = player.currentTrack
    return [
      playbackSessionTrackKey(player.hasPlaybackSession, track?.playlistKey, track?.id),
      track?.id ?? '',
      settings.defaultLyricSource,
      settings.preferWordTimedLyrics,
      localAudioPath(track) ?? '',
      track && biliSubtitleTarget(track) ? JSON.stringify([biliSubtitleTarget(track), biliSubtitlePreferences(settings), biliSubtitleRevision.value]) : '',
    ].join('|')
  }

  /** 同步载荷中的歌词：null 允许在线获取；空数组表示有意清空或解析失败。 */
  async function materializeSynced(track: TrackInfo, id: number): Promise<LyricLine[] | null> {
    try {
      // 原文不在解析时清洗：宣传语要留到副轨对齐时认出自己的译文和音译，署名由 displayLines 在对齐后统一过滤
      const synced = await materializeStoredLyrics(
        track.syncPayload,
        async content => mapBackendLyrics(await invoke<unknown>('parse_lrc_content', { content })),
        error => log.warn('stored translation or romanization not parsed:', summarizeLogError(error)),
      )
      if (synced?.length && id === request) rememberLyricSource(track, readSyncedLyricSource(track.syncPayload))
      return synced
    } catch (error) {
      log.warn('synced lyrics not materialized:', summarizeLogError(error))
      return []
    }
  }

  /** 字幕、服务器和模组自带的歌词原样显示，不拿在线匹配的结果改写（对齐 Android） */
  function keepsOwnLyrics(track: TrackInfo): boolean {
    const source = lyricSourceOf(track)
    return source === 'bilibili_cc' || source === SERVER_SOURCE || source === MOD_SOURCE
  }

  /** 缺逐字时间轴时后台换上 AMLL TTML / 酷狗的逐字版本；期间歌词被编辑或换歌就作废 */
  function upgradeWordTimed(track: TrackInfo, id: number) {
    if (keepsOwnLyrics(track)) return
    const baseline = lines.value
    if (!settings.preferWordTimedLyrics || !getPlaybackSourceKind(track) || hasWordTimedLyrics(baseline)) return
    if (resolveStoredLyricStateFromPayload(track.syncPayload).kind !== 'absent') return
    void improve(id, loadLyricsSingleFlight(track, () => fetchWordTimedLyrics({
      title: track.title, artist: track.artist, durationMs: track.durationMs || 0,
    }), 'word-timed').then(({ lines: upgrade, source }) => {
      const current = player.currentTrack
      if (id !== request || !settings.preferWordTimedLyrics || !sameSong(current, track) || !current) return
      if (!hasWordTimedLyrics(upgrade) || resolveStoredLyricStateFromPayload(current.syncPayload).kind !== 'absent') return
      const merged = mergeWordTimedLyricsWithBaseline(lines.value, upgrade)
      // 逐字时间轴来自 AMLL TTML / 酷狗，偏移按它们的默认算
      rememberLyricSource(current, source)
      lines.value = merged
      cache(current, merged)
      backfillSecondaryLyrics(current, id)
    }).catch(error => log.warn('word timed lyric upgrade unavailable:', summarizeLogError(error))))
  }

  function supplementDurationMs(track: TrackInfo): number {
    if (track.durationMs > 0) return track.durationMs
    // 只借用当前已加载音频的后端时长，队列删除可能只改变选中曲目
    return player.hasPlaybackSession && !player.isLoadingAudio && player.loadedPlaybackTrackKey === durationTrackKey(track)
      ? player.durationMs || 0 : 0
  }

  function durationTrackKey(track: TrackInfo): string {
    return JSON.stringify([track.playlistKey ?? null, track.id])
  }

  // 酷狗缺少副轨时跨平台补全，主歌词和逐字时间轴继续使用酷狗
  function backfillSecondaryLyrics(requestedTrack: TrackInfo, id: number) {
    const track = player.currentTrack
    if (!track || id !== request || !sameSong(track, requestedTrack)) return
    if (keepsOwnLyrics(track)) return
    if (normalizeLyricSource(lyricSourceOf(track)) === 'kugou') {
      const needs = kugouSecondaryLyricNeeds(lines.value, track.syncPayload, lyricSourceOf(track))
      if (!needs.translation && !needs.romanization) return
      void improve(id, supplementKugouLyrics({ ...track, durationMs: supplementDurationMs(track) }, lines.value, needs).then((supplement) => {
        const current = player.currentTrack
        if (id !== request || !sameSong(current, track) || !current) return
        const remaining = kugouSecondaryLyricNeeds(lines.value, current.syncPayload, lyricSourceOf(current))
        if (!remaining.translation && !remaining.romanization) return
        const baseline = lines.value
        const merged = mergeKugouSecondaryLyrics(baseline, supplement, remaining)
        if (!merged.some((line, index) => line.translation !== baseline[index].translation || line.roman !== baseline[index].roman)) return
        lines.value = merged
        cache(current, merged)
      }).catch(error => log.warn('kugou secondary lyrics unavailable:', summarizeLogError(error))))
      return
    }

    if (!shouldBackfillNeteaseRomanization(track.syncPayload, lines.value)) return
    const stillWanted = () => id === request && sameSong(player.currentTrack, track)
      && normalizeLyricSource(lyricSourceOf(player.currentTrack)) !== 'kugou'
      && shouldBackfillNeteaseRomanization(player.currentTrack?.syncPayload, lines.value)
    const songId = resolveKnownNeteaseLyricSongId(track)
    void improve(id, fetchNeteaseRomanization(track, songId).then(async (text) => {
      if (!text || !stillWanted()) return
      const roman = mapBackendLyrics(await invoke<unknown>('parse_lrc_content', { content: text }))
      if (!stillWanted()) return
      const merged = mergeParsedLyricsWithRomanization(lines.value, roman)
      if (!merged.some(line => line.roman)) return
      lines.value = merged
      cache(track, merged)
    }).catch(error => log.warn('netease romanization backfill unavailable:', summarizeLogError(error))))
  }

  /** Replace old lyrics immediately, then apply saved/local, preferred, CC and music fallbacks in order. */
  async function load() {
    const id = nextRequest()
    pending.value = true
    try {
      await loadLines(id)
    } finally {
      if (id === request) pending.value = false
    }
  }

  async function loadLines(id: number) {
    loadedKey = loadKey()
    const track = player.hasPlaybackSession ? player.currentTrack : null
    // 换曲瞬间立即撤下旧词：旧词挂着时歌词视图会把归零的进度当成大幅回跳
    lines.value = []
    subtitle.value = null
    autoMatched.value = false
    if (!track) {
      loading.value = false
      return
    }

    if (lyricSourceOf(track) === 'bilibili_cc') rememberLyricSource(track, null)
    const cached = await getCachedLyrics(track, () => id === request)
    if (id !== request) return
    lines.value = cached || []
    loading.value = true
    try {
      // 同步歌词最优先（Android 匹配的歌词经云同步落在 syncPayload，必须压过本地旧缓存）
      const synced = await materializeSynced(track, id)
      if (id !== request) return
      if (synced !== null) {
        lines.value = synced
        if (synced.length) {
          cache(track, synced)
          backfillSecondaryLyrics(track, id)
        }
        return
      }

      const cachedSource = cached?.length ? (lyricSourceOf(track) ?? '').toLowerCase().replace(/_/g, '') : null
      if (cachedSource === 'localedit') return

      // Downloaded Bilibili tracks can have edited sidecars; read them before online subtitles.
      // Downloaded server tracks must keep their lyrics while the server is unreachable.
      const audioPath = localAudioPath(track)
      if (audioPath) {
        const local = mapBackendLyrics(await invoke<unknown>('load_local_lyrics', { audioPath }).catch(() => []))
        if (id !== request) return
        if (local.length) {
          rememberLyricSource(track, 'local')
          lines.value = local
          return
        }
      }
      // 服务器歌曲的下载删掉后，记着的 local 不再有文件可读，下面照常向服务器核对
      if (cachedSource === 'local' && !isServerTrack(track)) return

      // 设了默认歌词源时先按它匹配（Android tryGetPreferredLyricSourceResult），缓存已是该来源就直接用
      const preferredSource = preferredLyricMatchSource(getPlaybackSourceKind(track), settings.defaultLyricSource)
      if (preferredSource) {
        if (cached?.length && normalizeLyricSource(lyricSourceOf(track)) === preferredSource) {
          backfillSecondaryLyrics(track, id)
          return
        }
        const preferred = await fetchPreferredSourceLyrics(track, preferredSource, settings.preferWordTimedLyrics)
          .catch(error => { log.warn('preferred lyric source unavailable:', summarizeLogError(error)); return null })
        if (id !== request) return
        if (preferred?.lines.length) {
          // 默认歌词源只收歌名、歌手、时长都对得上的高置信度结果，不必再请用户核对
          rememberLyricSource(track, preferred.source)
          rememberAutoSearchTitle(track.id, null)
          lines.value = preferred.lines
          cache(track, preferred.lines)
          backfillSecondaryLyrics(track, id)
          return
        }
      }

      const cc = await loadBiliSubtitleLyrics(track, biliSubtitlePreferences(settings))
        .catch(error => { log.warn('Bilibili subtitles unavailable:', summarizeLogError(error)); return null })
      if (id !== request) return
      if (cc?.lines.length) {
        rememberLyricSource(track, cc.source)
        subtitle.value = cc
        lines.value = cc.lines
        return
      }

      const keepCached = () => {
        autoMatched.value = isGuessedLyricSource(lyricSourceOf(track))
        if (!preferredSource) upgradeWordTimed(track, id)
        backfillSecondaryLyrics(track, id)
      }
      // 服务器上的歌词随时可能更新，缓存里在线匹配到的也可能只是当时连不上服务器：先显示缓存，再向服务器核对
      const recheck = !!cached?.length && isServerTrack(track)
      if (cached?.length && !recheck) return keepCached()

      // 自动取词随逐词偏好变化（YouTube 曲目的跨平台匹配、B 站先取 AMLL），偏好写进在途请求的键
      const preferWordTimed = settings.preferWordTimedLyrics
      const fetched = await loadLyricsSingleFlight(track, () =>
        fetchAutomaticLyrics(track, getPlaybackSourceKind(track), preferWordTimed), 'baseline', { preferWordTimed })
        .catch((error) => {
          if (!recheck) throw error
          log.warn('server lyrics not checked:', summarizeLogError(error))
          return null
        })
      if (id !== request) return
      // 服务器没有歌词或暂时连不上时后端会改用在线匹配，不比已有的这份可靠
      if (!fetched || (recheck && fetched.source !== SERVER_SOURCE)) return keepCached()
      rememberLyricSource(track, fetched.source)
      rememberAutoSearchTitle(track.id, fetched.searchTitle ?? null)
      lines.value = fetched.lines
      // fetch_lyrics 会先读音频旁的歌词文件，YouTube 曲目还有视频自带歌词，这些都不用核对
      autoMatched.value = fetched.lines.length > 0 && isGuessedLyricSource(fetched.source)
      cache(track, fetched.lines)
      upgradeWordTimed(track, id)
      backfillSecondaryLyrics(track, id)
    } catch (error) {
      log.error('lyrics not loaded:', { trackId: track.id, error: summarizeLogError(error) })
      const restored = await getCachedLyrics(track, () => id === request)
      if (id === request) lines.value = restored || cached || []
    } finally {
      if (id === request) loading.value = false
    }
  }

  watch(loadKey, (key) => {
    if (key === loadedKey) return
    if (consumers > 0) {
      void load()
      return
    }
    nextRequest()
    loadedKey = null
    lines.value = []
    subtitle.value = null
    autoMatched.value = false
    loading.value = false
    pending.value = false
  })

  // 起播时未知的时长补齐后，才有条件可靠地匹配其他平台
  watch(() => player.currentTrack ? supplementDurationMs(player.currentTrack) : 0, (durationMs) => {
    const track = player.currentTrack
    if (track && durationMs && durationMs > 0 && consumers > 0 && !loading.value && loadedKey === loadKey()
      && normalizeLyricSource(lyricSourceOf(track)) === 'kugou') {
      backfillSecondaryLyrics(track, request)
    }
  })

  /** 界面开始显示歌词；返回的函数在界面关闭时调用 */
  function acquire(): () => void {
    consumers++
    inUse.value = true
    if (loadedKey !== loadKey()) void load()
    let released = false
    return () => {
      if (released) return
      released = true
      consumers = Math.max(0, consumers - 1)
      inUse.value = consumers > 0
    }
  }

  /** 用户编辑、匹配、获取歌曲信息换上的歌词：作废进行中的加载与升级，免得被它们盖回去 */
  function replace(next: LyricLine[]) {
    nextRequest()
    loadedKey = loadKey()
    loading.value = false
    pending.value = false
    lines.value = next
    subtitle.value = null
    autoMatched.value = false
  }

  /** 等模组回答的时候先留着它上次改的；没有模组要改了就换回原来的 */
  watch([lines, () => modLyrics()?.changers() ?? ''], async ([source, changers], _, onCleanup) => {
    let wanted = true
    onCleanup(() => { wanted = false })
    const track = player.currentTrack
    const asked = track && source.length && changers ? modLyrics()?.change(track, source).catch(error => {
      log.warn('lyrics not changed by mods:', summarizeLogError(error))
      return null
    }) : null
    const apply = async () => {
      const changed = await asked
      if (wanted) modded.value = changed ? { source, lines: changed } : null
    }
    await improve(request, apply())
  })

  /** 去掉制作信息的歌词。补上时长这类曲目变化不影响内容时，沿用同一个数组 */
  const sourceLines = computed<LyricLine[]>((previous) => {
    const shown = modded.value?.source === lines.value ? modded.value.lines : lines.value
    const next = subtitle.value ? shown : filterLyricCreditMetadataLines(shown, player.currentTrack)
    const same = previous?.length === next.length && next.every((line, index) => line === previous[index])
    return same ? previous : next
  })
  const displayLines = computed(() =>
    wordTimed.value?.source === sourceLines.value ? wordTimed.value.lines : sourceLines.value)

  /** 给 `source` 换上逐字时间；传 null 换回原来的 */
  function applyWordTimes(source: LyricLine[], timed: LyricLine[] | null) {
    wordTimed.value = timed ? { source, lines: timed } : null
  }

  return { lines: displayLines, sourceLines, loading, pending, improving, subtitle, autoMatched, inUse, acquire, replace, applyWordTimes }
})
