import { nextTick, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { trackSwitchCounter } from '@/stores/player/trackSwitches'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { toEditableLyricsText, toEditableTranslationText } from '@/modules/lyrics/lyricsFormat'
import { fetchLyrics, fetchQqSongLyrics } from '@/modules/lyrics/lyricsFetch'
import { rememberLyricSource } from '@/modules/lyrics/lyricSource'
import { customInfoOnly, INFO_LABELS, withoutCustomInfo, type CustomInfo } from '@/modules/lyrics/customInfo'
import { persistTrackSyncPayload } from '@/modules/lyrics/syncTrackPayload'
import { createLogger } from '@/utils/logger'
import { runPageWork } from '@/modules/persistence/pageWork'
import { resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import type { LyricLine, TrackInfo } from '@/types/track'
import { useEditTarget } from './editTarget'
import {
  loadQqSearchResultLyrics,
  lyricSourceForPlatform,
  parseLyricsFromSearchResult,
  type SearchResultLyrics,
} from './searchResultLyrics'
import type { InfoSearchPlatform, InfoSearchResult, NowPlayingSheetContext } from './types'

const log = createLogger('now-playing')

/** 改成了什么，null 是还原 */
type InfoEdits = Partial<Record<keyof CustomInfo, string | null>>
/** 没能存进歌单的改动。关掉播放页、换歌或从歌单重新点播以后，再保存一次仍能补上 */
const unsavedEdits = new Map<string, InfoEdits>()

/** 同步来的分 P 可能共用一个 id，各记各的 */
const songKey = (track: TrackInfo) => JSON.stringify([track.id, track.playlistKey, resolveBiliVideoSkipCid(track)])

function splitEdits(edits: InfoEdits) {
  const fields = Object.keys(edits) as (keyof CustomInfo)[]
  const values: CustomInfo = {}
  // 还原的不能带空值，补改动时会把歌名抹掉
  for (const field of fields) if (edits[field] !== null) values[field] = edits[field]
  const restored = INFO_LABELS.filter(label => edits[label] === null)
  return { fields, values, restored }
}

/** 「获取歌曲信息」搜索并按字段回填，以及手工「编辑歌曲信息」 */
export function useTrackInfoEditing(context: NowPlayingSheetContext) {
  const { ipc, goToSubView, goBackToMain, cacheLyricsForTrack, commitLyricsToTrack } = context
  const player = usePlayerStore()
  const settings = useSettingsStore()
  const toast = useToastStore()
  const currentLyrics = useCurrentLyricsStore()
  const { t } = useI18n()

  // 获取歌曲信息（搜索）
  const searchQuery = ref('')
  const searchResults = ref<InfoSearchResult[]>([])
  const isSearching = ref(false)
  const infoSearchPlatform = ref<InfoSearchPlatform>('netease')
  const infoApplyCandidate = ref<InfoSearchResult | null>(null)
  /** QQ 结果要在应用时取歌词，期间禁用「应用」避免重复提交 */
  const isApplyingInfo = ref(false)
  const applyInfoFields = ref({
    title: true,
    artist: true,
    cover: true,
    lyrics: true,
  })

  /**
   * 换歌计数。从 A 切到 B 再切回 A 时 id、playlistKey 都对得上，只比它们拦不住换歌前发起的取词，
   * 旧结果会盖掉用户这期间在歌词编辑器里存下的歌词
   */
  const trackSwitches = trackSwitchCounter(player)
  const { lockEditTarget, editTargetChanged } = useEditTarget()

  /** 把刚改的几项写进歌单，连同上次没写成的，返回写成没有 */
  async function persistInfo(changed: InfoEdits): Promise<boolean> {
    if (!player.currentTrack) return true
    const song = songKey(player.currentTrack)
    const edits = { ...unsavedEdits.get(song), ...changed }
    const { fields, values, restored } = splitEdits(edits)
    if (!fields.length) return true
    // 从歌单重新点播的那一份没有上次的改动，先补上
    if (fields.some(field => !(field in changed))) {
      player.saveCustomTrackInfo(values)
      player.restoreOriginalTrackInfo(restored)
    }
    const saved = await persistTrackSyncPayload(customInfoOnly(player.currentTrack, fields, restored)) !== null
    // 等的时候可能又有别的写入，只动这一次的几项
    const others = Object.entries(unsavedEdits.get(song) ?? {}).filter(([field]) => !(field in edits))
    unsavedEdits.set(song, { ...Object.fromEntries(others), ...(saved ? {} : edits) })
    return saved
  }

  function reportSaved(saved: boolean, message: string) {
    if (saved) toast.success(message)
    else toast.error(t('player.info_playlist_save_failed'))
  }

  /** 搜过之后才显示「无搜索结果」 */
  const infoSearched = ref(false)
  /** 网络被拦截、限流、接口报错时显示搜索失败，不能当成没有结果（对齐 Android error_search_failed） */
  const infoSearchFailed = ref(false)
  let infoSearchRequest = 0

  // 打开即按当前歌名搜一次（对齐 Android），不用再手动点搜索
  function openInfoSearch() {
    lockEditTarget()
    searchQuery.value = player.currentTrack?.title || ''
    searchResults.value = []
    infoApplyCandidate.value = null
    infoSearched.value = false
    applyInfoFields.value = { title: true, artist: true, cover: true, lyrics: true }
    goToSubView('search')
    void doSearch()
  }

  function selectInfoSearchPlatform(platform: InfoSearchPlatform) {
    if (infoSearchPlatform.value === platform) return
    infoSearchPlatform.value = platform
    void doSearch()
  }

  async function doSearch() {
    const q = searchQuery.value.trim()
    const request = ++infoSearchRequest
    searchResults.value = []
    infoApplyCandidate.value = null
    infoSearchFailed.value = false
    if (!q) {
      isSearching.value = false
      infoSearched.value = false
      return
    }
    isSearching.value = true
    const platform = infoSearchPlatform.value
    try {
      const results = await ipc.search(q, platform)
      if (request === infoSearchRequest) searchResults.value = results
    } catch (e) {
      log.error('Search failed:', e)
      if (request === infoSearchRequest) infoSearchFailed.value = true
    } finally {
      if (request === infoSearchRequest) {
        isSearching.value = false
        infoSearched.value = true
      }
    }
  }

  const fieldPickerRef = ref<HTMLElement | null>(null)

  function applySearchResult(result: InfoSearchResult) {
    infoApplyCandidate.value = result
    applyInfoFields.value = {
      title: !!result.title,
      artist: !!result.artist,
      cover: !!(result.cover_url || result.coverUrl),
      lyrics: true,
    }
    // 字段选择面板默认可能在滚动区外, 选中后滚到可见位置
    void nextTick(() => {
      fieldPickerRef.value?.scrollIntoView({ behavior: 'smooth', block: 'nearest' })
    })
  }

  async function confirmApplySearchResult() {
    if (isApplyingInfo.value) return
    isApplyingInfo.value = true
    try {
      await runPageWork(applySelectedSearchResult)
    } finally {
      isApplyingInfo.value = false
    }
  }

  async function applySelectedSearchResult() {
    const result = infoApplyCandidate.value
    const track = player.currentTrack
    const switches = trackSwitches.value
    if (!result || !track || editTargetChanged()) return
    const patch: CustomInfo = {}
    if (applyInfoFields.value.title) patch.title = result.title || track.title || ''
    if (applyInfoFields.value.artist) patch.artist = result.artist || track.artist || ''
    if (applyInfoFields.value.cover) patch.coverUrl = result.cover_url || result.coverUrl || track.coverUrl || ''
    let saved = true
    if (Object.keys(patch).length > 0) {
      if (result.id) patch.matchedSongId = String(result.id)
      // 展示字段与 syncPayload custom* 一起更新, 并写回本地歌单供同步上传 (对齐 Android)
      player.saveCustomTrackInfo(patch)
      saved = await persistInfo(patch)
    }
    const lyricsError = applyInfoFields.value.lyrics ? await applySearchResultLyrics(result, track, switches) : null
    if (lyricsError) toast.error(lyricsError)
    else reportSaved(saved, t('player.info_applied'))
    infoApplyCandidate.value = null
    goBackToMain()
  }

  /** 取词要联网，期间可能已经换歌：歌词只写回发起应用的那一首，中途换过歌（哪怕又切回来）就作废 */
  function isStillCurrentTrack(track: TrackInfo, switches: number): boolean {
    const current = player.currentTrack
    return switches === trackSwitches.value && !!current && current.id === track.id
      && (current.playlistKey ?? '') === (track.playlistKey ?? '')
  }

  async function writeLyricsToCurrentTrack(
    lines: LyricLine[],
    rawLyric: string,
    rawTranslated: string | null,
    source: string,
    rawRomanized?: string | null,
  ) {
    rememberLyricSource(player.currentTrack, source)
    currentLyrics.replace(lines)
    cacheLyricsForTrack(player.currentTrack, lines)
    await commitLyricsToTrack(rawLyric, rawTranslated, source, rawRomanized)
  }

  /** 返回要提示的错误；写入成功或已换歌放弃写入时返回 null */
  async function applySearchResultLyrics(result: InfoSearchResult, track: TrackInfo, switches: number): Promise<string | null> {
    const source = lyricSourceForPlatform(result.source || result.platform)
    const idText = String(result.id || '')
    const qqSongMid = idText.startsWith('qq:') ? idText.replace('qq:', '') : null
    try {
      if (qqSongMid) {
        // QQ 结果选中后才取歌词；取不到只提示，不换成其他平台的歌词（对齐 Android fillLyrics）
        let direct: SearchResultLyrics | null
        try {
          direct = await loadQqSearchResultLyrics(
            result, qqSongMid, settings.preferWordTimedLyrics, fetchQqSongLyrics, ipc.parseLrc,
          )
        } catch (e) {
          log.warn('QQ lyrics for the selected result unavailable:', e)
          return isStillCurrentTrack(track, switches) ? t('player.lyrics_match_failed', { error: String(e) }) : null
        }
        if (!isStillCurrentTrack(track, switches)) {
          log.warn('Track changed while fetching QQ lyrics, not applied')
          return null
        }
        if (!direct || direct.lines.length === 0) return t('player.lyrics_match_empty')
        await writeLyricsToCurrentTrack(
          direct.lines, direct.rawLyric, direct.rawTranslated, direct.source ?? source, direct.rawRomanized,
        )
        return null
      }
      const direct = await parseLyricsFromSearchResult(result, ipc.parseLrc)
      if (direct && direct.lines.length > 0) {
        if (isStillCurrentTrack(track, switches)) {
          await writeLyricsToCurrentTrack(direct.lines, direct.rawLyric, direct.rawTranslated, direct.source ?? source)
        }
        return null
      }
      const neteaseId = idText.startsWith('netease:') ? parseInt(idText.replace('netease:', '')) : null
      const fetched = await fetchLyrics({
        title: result.title || player.currentTrack?.title || '',
        artist: result.artist || player.currentTrack?.artist || '',
        durationSecs: Math.floor((result.duration_ms || player.currentTrack?.durationMs || 0) / 1000),
        audioPath: null,
        neteaseId,
        qqSongMid: null,
        youtubeVideoId: null,
      })
      if (!isStillCurrentTrack(track, switches)) {
        log.warn('Track changed while fetching lyrics, not applied')
        return null
      }
      if (fetched.lines.length) {
        const actualSource = fetched.source ? lyricSourceForPlatform(fetched.source) : source
        // 兜底在线歌词同样写回 syncPayload, 否则不同步且重启即丢
        await writeLyricsToCurrentTrack(
          fetched.lines,
          toEditableLyricsText(fetched.lines),
          toEditableTranslationText(fetched.lines) || null,
          actualSource,
        )
      }
    } catch (e) {
      log.warn('Apply info lyrics failed:', e)
    }
    return null
  }

  // 编辑歌曲信息
  const editTitle = ref('')
  const editArtist = ref('')
  const editCoverUrl = ref('')
  /** 打开表单时显示的内容，用来认出用户改了哪几项 */
  let openedInfo = { title: '', artist: '', coverUrl: '' }

  /** 上次没存进歌单的改动也显示出来，从歌单重新点播的那一份没有 */
  function shownInfo(track: TrackInfo | null) {
    const { values, restored } = splitEdits((track && unsavedEdits.get(songKey(track))) ?? {})
    const shown: Partial<TrackInfo> = { ...track, ...(track && withoutCustomInfo(track, restored)) }
    return {
      title: values.title ?? shown.title ?? '', artist: values.artist ?? shown.artist ?? '', coverUrl: values.coverUrl ?? shown.coverUrl ?? '',
    }
  }

  function openEditInfo() {
    lockEditTarget()
    openedInfo = shownInfo(player.currentTrack)
    editTitle.value = openedInfo.title
    editArtist.value = openedInfo.artist
    editCoverUrl.value = openedInfo.coverUrl
    goToSubView('editinfo')
  }

  async function saveEditInfo() {
    const track = player.currentTrack
    if (!track || editTargetChanged()) return
    // 没动过的字段不写：显示的可能是模组改的，写进去就成了用户改的
    const info: CustomInfo = {}
    if (editTitle.value !== openedInfo.title) info.title = editTitle.value
    if (editArtist.value !== openedInfo.artist) info.artist = editArtist.value
    if (editCoverUrl.value !== openedInfo.coverUrl) info.coverUrl = editCoverUrl.value
    // 手工编辑与匹配同路: custom* 进 syncPayload 并落盘, 否则重启即丢且不同步
    if (Object.keys(info).length) player.saveCustomTrackInfo(info)
    // 先回主页：等写完再回，会关掉用户这期间打开的别的页面
    goBackToMain()
    reportSaved(await persistInfo(info), t('player.info_applied'))
  }

  async function restoreInfo() {
    if (editTargetChanged()) return
    const unsaved = player.currentTrack && unsavedEdits.get(songKey(player.currentTrack))
    // 上次没写成的也一起还原，不能再补上
    const restored = [...player.restoreOriginalTrackInfo(), ...INFO_LABELS.filter(label => unsaved && label in unsaved)]
    goBackToMain()
    reportSaved(await persistInfo(Object.fromEntries(restored.map(label => [label, null]))), t('player.info_restored'))
  }

  return {
    searchQuery,
    searchResults,
    isSearching,
    infoSearchPlatform,
    infoApplyCandidate,
    isApplyingInfo,
    applyInfoFields,
    infoSearched,
    infoSearchFailed,
    fieldPickerRef,
    openInfoSearch,
    selectInfoSearchPlatform,
    doSearch,
    applySearchResult,
    confirmApplySearchResult,
    editTitle,
    editArtist,
    editCoverUrl,
    openEditInfo,
    saveEditInfo,
    restoreInfo,
  }
}
