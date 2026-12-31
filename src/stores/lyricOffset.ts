// 逐曲歌词偏移 store：对齐 Android 的两层偏移模型
//
//   - 各歌词来源的默认偏移: settings 里网易云、QQ 音乐、酷狗、LRCLIB、AMLL TTML 五项
//   - 逐曲用户偏移(delta): 默认 0, 只有对该曲手动微调后才非 0, 本地持久化并随同步上传
// 有效偏移 = 当前歌词来源的默认 + delta。界面显示和编辑有效偏移（绝对值），这里换算成 delta 存。
// delta 以曲目 id 为键存本地, 并可从同步载荷里读取 Android 写下的逐曲值(sync-in)。
import { defineStore } from 'pinia'
import { onScopeDispose, ref, watch } from 'vue'
import { useSettingsStore } from '@/stores/settings'
import {
  clampLyricOffsetMs,
  LYRIC_OFFSET_SOURCES,
  normalizeLyricSource,
  readSyncedLyricSource,
  readSyncedUserOffsetMs,
  rebaseLyricUserOffsetMs,
  resolveLyricDefaultOffsetMs,
  resolveLyricOffsetSource,
  shouldRebaseLyricOffset,
  withUpdatedUserOffsetPayload,
  type LyricOffsetSource,
} from '@/modules/lyrics/lyricOffset'
import {
  hasOtherParts, lyricUserOffsetStorageKey, recordedLyricOffsetKey, wholeVideoOffsetKey,
} from '@/modules/lyrics/lyricOffsetKey'
import { editedOnly } from '@/modules/lyrics/customInfo'
import { lyricSourceOf } from '@/modules/lyrics/lyricSource'
import { persistTrackSyncPayload } from '@/modules/lyrics/syncTrackPayload'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import {
  LEGACY_LYRIC_OFFSETS_KEY,
  persistUserData,
  preloadedUserData,
} from '@/modules/persistence/userData'
import { createLogger } from '@/utils/logger'

const STORAGE_KEY = LEGACY_LYRIC_OFFSETS_KEY
// 每首调过偏移的歌的本机记录（见 SongOffsetMeta），只存本机
const META_STORAGE_KEY = 'neri:lyric-offset-meta'
const LEGACY_SOURCES_STORAGE_KEY = 'neri:lyric-offset-sources'
const FIRST_RETRY_MS = 2_000
const LONGEST_RETRY_MS = 60_000
const log = createLogger('lyric-offset')

type OffsetTrack =
  | (Partial<Pick<TrackInfo, 'id' | 'album' | 'title' | 'artist' | 'durationMs' | 'source' | 'playlistKey'>> & {
      syncPayload?: Record<string, unknown> | null
    })
  | null
  | undefined

type SongSource = LyricOffsetSource | 'none'

interface SongOffsetMeta {
  /// 调整时用的是哪个来源的默认。调过的歌固定按它算有效偏移，歌词来源后来变了（换成
  /// AMLL 逐字歌词、缓存过期改用别的源）也不跳；改这个来源的默认时据此 rebase
  source: SongSource
  /** 没在播放的歌归零、又没有本地记录时，载荷里那份旧 delta；读到它时按 0 算 */
  zeroedPayload?: number
}

const SETTING_KEYS = {
  netease: 'cloudMusicOffset',
  qq: 'qqMusicOffset',
  kugou: 'kugouOffset',
  lrclib: 'lrclibOffset',
  amll_ttml: 'amllTtmlOffset',
  bilibili_cc: 'biliCcSubtitleOffset',
} as const satisfies Record<LyricOffsetSource, string>

function playbackSourceOf(track: OffsetTrack): string | null {
  if (!track) return null
  if (track.source) return track.source
  const id = track.id ?? ''
  const index = id.indexOf(':')
  return index > 0 ? id.slice(0, index) : null
}

// 没记下来源的旧偏移：按曲目键的播放来源推断（netease:123 → 网易云），与改版前一致
function inferredSongSource(key: string): SongSource {
  return resolveLyricOffsetSource(null, key.slice(0, Math.max(0, key.indexOf(':')))) ?? 'none'
}

function sanitizeOffsets(parsed: unknown): Record<string, number> {
  if (!parsed || typeof parsed !== 'object') return {}
  const result: Record<string, number> = {}
  for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
    const num = clampLyricOffsetMs(typeof value === 'number' ? value : Number(value))
    // 0 是恢复过默认，要留着：播放队列和播放历史里的副本还带着旧偏移
    if (key && (num !== 0 || value === 0)) result[key] = num
  }
  return result
}

function readStored(): Record<string, number> {
  const preloaded = preloadedUserData()
  if (preloaded) return sanitizeOffsets(preloaded.lyricOffsets)
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    return raw ? sanitizeOffsets(JSON.parse(raw)) : {}
  } catch {
    // 本地缓存损坏时降级为空表, 不阻断偏移功能
    return {}
  }
}

function readSongMeta(): Record<string, SongOffsetMeta> {
  const isSource = (value: unknown): value is SongSource =>
    value === 'none' || (LYRIC_OFFSET_SOURCES as readonly unknown[]).includes(value)
  const finite = (value: unknown) => (typeof value === 'number' && Number.isFinite(value) ? value : undefined)
  try {
    const result: Record<string, SongOffsetMeta> = {}
    // 早期版本只记了来源
    const legacy = JSON.parse(localStorage.getItem(LEGACY_SOURCES_STORAGE_KEY) || '{}') as Record<string, unknown>
    for (const [key, value] of Object.entries(legacy)) {
      if (isSource(value)) result[key] = { source: value }
    }
    const parsed = JSON.parse(localStorage.getItem(META_STORAGE_KEY) || '{}') as Record<string, unknown>
    for (const [key, value] of Object.entries(parsed)) {
      const meta = value as Partial<SongOffsetMeta> | null
      if (!meta || !isSource(meta.source)) continue
      result[key] = { source: meta.source, zeroedPayload: finite(meta.zeroedPayload) }
    }
    return result
  } catch {
    return {}
  }
}

function writeSongMeta(map: Record<string, SongOffsetMeta>) {
  try {
    localStorage.setItem(META_STORAGE_KEY, JSON.stringify(map))
  } catch (error) {
    log.warn('lyric offset metadata not saved:', error)
  }
}

function writeStored(map: Record<string, number>) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(map))
  } catch (error) {
    log.warn('lyric offsets not saved locally:', error)
  }
}

export const useLyricOffsetStore = defineStore('lyricOffset', () => {
  const settings = useSettingsStore()
  const offsets = ref<Record<string, number>>(readStored())
  const songMeta = ref<Record<string, SongOffsetMeta>>(readSongMeta())

  /** 还没写进数据库的换算，`from` 是数据库里现有的值；手动调整没存上的不看现有的值，记成 null */
  const unsaved = new Map<string, { from: number | null; to: number }>()
  /** 正在写的手动调整，值是最后一次的序号。写完之前它的换算先等着：数据库里还不是界面上的值 */
  const setting = new Map<string, number>()
  let setCount = 0
  let saving = false
  let retryDelay = FIRST_RETRY_MS
  let retryTimer: ReturnType<typeof setTimeout> | undefined
  onScopeDispose(() => clearTimeout(retryTimer))

  /** 没写进去多半是数据库正忙，过一会儿再试，一直不行就越隔越久 */
  function retryLater() {
    clearTimeout(retryTimer)
    retryTimer = setTimeout(() => { void saveRebased() }, retryDelay)
    retryDelay = Math.min(retryDelay * 2, LONGEST_RETRY_MS)
  }

  async function isWritten(command: 'set_lyric_offset' | 'rebase_lyric_offsets', args: Record<string, unknown>): Promise<boolean> {
    try {
      await persistUserData(command, args)
      return true
    } catch (error) {
      log.error(`${command} failed:`, error)
      return false
    }
  }

  /**
   * 一次只写一批：上一批没存上时，这次要从数据库里的旧值换算到最新值。
   * 按界面上的值算会对不上，后端当成同步刚换过，之后每次换算都被跳过
   */
  async function saveRebased() {
    if (saving) return
    saving = true
    for (;;) {
      const batch = [...unsaved].filter(([key]) => !setting.has(key)).map(([key, change]) => ({ key, change, sent: { ...change } }))
      if (batch.length === 0) break
      const saved = await isWritten('rebase_lyric_offsets', { changes: Object.fromEntries(batch.map(({ key, sent }) => [key, sent])) })
      // 写的时候又手动调过、或者同步换过的，已经不是这一条了
      const current = batch.filter(({ key, change }) => unsaved.get(key) === change)
      if (!saved) {
        // 写的时候又换算过的还没试过，再写一次；没有新的就过一会儿再试
        const tried = new Set(current.filter(({ change, sent }) => change.to === sent.to).map(({ key }) => key))
        if ([...unsaved.keys()].every(key => tried.has(key) || setting.has(key))) {
          retryLater()
          break
        }
        continue
      }
      retryDelay = FIRST_RETRY_MS
      for (const { key, change, sent } of current) {
        if (change.to === sent.to) unsaved.delete(key)
        else change.from = sent.to
      }
    }
    saving = false
  }

  /** `edited` 是正在播放的那首，歌单里的那一份也要改；两边都写上了才算 */
  async function isEditWritten(trackKey: string, offsetMs: number, edited: TrackInfo | null): Promise<boolean> {
    const isRecorded = isWritten('set_lyric_offset', { trackKey, offsetMs })
    if (!edited) return isRecorded
    // 两次写入按发出的先后排队
    const inPlaylists = await persistTrackSyncPayload(edited)
    return await isRecorded && inPlaylists !== null
  }

  async function saveOffset(trackKey: string, offsetMs: number, edited: TrackInfo | null) {
    const turn = ++setCount
    setting.set(trackKey, turn)
    unsaved.delete(trackKey)
    const failed = !await isEditWritten(trackKey, offsetMs, edited)
    // 又调了一次，由那一次接着处理
    if (setting.get(trackKey) !== turn) return
    setting.delete(trackKey)
    const isWaiting = unsaved.size > 0
    if (failed) {
      const waiting = unsaved.get(trackKey)
      if (waiting) waiting.from = null
      else if (offsets.value[trackKey] === offsetMs) unsaved.set(trackKey, { from: null, to: offsetMs })
    }
    if (isWaiting) await saveRebased()
    else if (failed) retryLater()
  }

  function defaults(): Record<LyricOffsetSource, number> {
    return Object.fromEntries(
      LYRIC_OFFSET_SOURCES.map(source => [source, settings[SETTING_KEYS[source]]]),
    ) as Record<LyricOffsetSource, number>
  }

  function updateMeta(change: (next: Record<string, SongOffsetMeta>) => void) {
    const next = { ...songMeta.value }
    change(next)
    songMeta.value = next
    writeSongMeta(next)
  }

  /** 分 P 没有自己的记录时，用旧版记在整个视频名下的 */
  function metaOf(key: string): SongOffsetMeta | undefined {
    return songMeta.value[key] ?? songMeta.value[wholeVideoOffsetKey(key)]
  }

  function forgetMeta(meta: Record<string, SongOffsetMeta>, key: string) {
    delete meta[key]
    if (!hasOtherParts(offsets.value, key)) delete meta[wholeVideoOffsetKey(key)]
  }

  /** 正在显示的歌词来自哪个来源；不知道时按播放来源 */
  function lyricOffsetSourceFor(track: OffsetTrack): LyricOffsetSource | null {
    return resolveLyricOffsetSource(lyricSourceOf(track), playbackSourceOf(track))
  }

  /// 有效偏移用哪个来源的默认：调过的歌固定用调整时的来源（改版前调的、Android 同步来的
  /// 按曲目键推断，与当时的口径一致），没调过的跟着正在显示的歌词走
  function offsetSourceFor(track: OffsetTrack): LyricOffsetSource | null {
    const key = lyricUserOffsetStorageKey(track)
    if (key && getUserOffsetMs(track) !== 0) {
      const source = metaOf(key)?.source ?? inferredSongSource(key)
      // 旧版按「无默认（0）」记下的歌：同步出去的 delta 在 Android 上叠的是网易云/QQ 默认，这里跟着算
      if (source !== 'none') return source
    }
    return lyricOffsetSourceFor(track)
  }

  /// offsetSourceFor 的结果只是兜底猜的：B 站、YouTube、本地曲目的歌词没记下来源时，
  /// 和 Android 一样按网易云默认算，但歌词并不一定来自网易云
  function offsetSourceIsGuessed(track: OffsetTrack): boolean {
    const key = lyricUserOffsetStorageKey(track)
    const recorded = key && getUserOffsetMs(track) !== 0 ? metaOf(key)?.source : undefined
    if (recorded && recorded !== 'none') return false
    const shown = normalizeLyricSource(lyricSourceOf(track))
    if (shown && shown !== 'none') return false
    const playback = playbackSourceOf(track)
    return playback !== 'netease' && playback !== 'qq'
  }

  function defaultOffsetMs(source: LyricOffsetSource | null): number {
    return resolveLyricDefaultOffsetMs(source, defaults())
  }

  // 逐曲用户偏移(delta): 本地覆盖优先, 其次同步载荷里的 Android 值, 否则 0
  function getUserOffsetMs(track: OffsetTrack): number {
    const key = lyricUserOffsetStorageKey(track)
    const recorded = recordedLyricOffsetKey(offsets.value, key)
    if (recorded) return offsets.value[recorded]
    const synced = clampLyricOffsetMs(readSyncedUserOffsetMs(track))
    // 归零后载荷里还是旧 delta；载荷被同步换成别的值时再采信
    return key && synced === metaOf(key)?.zeroedPayload ? 0 : synced
  }

  function shouldResetOffsetForMatch(track: OffsetTrack, nextSource: SongSource): boolean {
    if (getUserOffsetMs(track) === 0) return false
    const previousSource = normalizeLyricSource(lyricSourceOf(track) ?? readSyncedLyricSource(track?.syncPayload))
      ?? lyricOffsetSourceFor(track)
    const calibratedSource = metaOf(lyricUserOffsetStorageKey(track))?.source
    if (previousSource !== nextSource) return true
    // 只有明确记录的校准来源才能判定现有调整属于其他平台
    return calibratedSource !== undefined && calibratedSource !== 'none' && calibratedSource !== nextSource
  }

  function writeLocalOffset(key: string, delta: number, hadOffset: boolean, edited: TrackInfo | null = null) {
    const next = { ...offsets.value }
    // 没有偏移的歌归零不用记；偏移是同步来的要记，播放历史里的副本还带着它
    if (delta === 0 && !hadOffset && !recordedLyricOffsetKey(next, key)) {
      if (edited) void persistTrackSyncPayload(edited)
      return
    }
    // 整个视频名下的那一条由这一集接手，与后端 lyric_offsets::set 一致
    if (!hasOtherParts(next, key)) delete next[wholeVideoOffsetKey(key)]
    next[key] = delta
    offsets.value = next
    if (preloadedUserData()) {
      void saveOffset(key, delta, edited)
      return
    }
    writeStored(next)
    if (edited) void persistTrackSyncPayload(edited)
  }

  // 歌词替换会一起写入新的曲目载荷，这里只清掉本地偏移
  function clearLocalUserOffset(track: OffsetTrack) {
    const key = lyricUserOffsetStorageKey(track)
    if (!key) return
    writeLocalOffset(key, 0, getUserOffsetMs(track) !== 0)
    updateMeta(meta => { forgetMeta(meta, key) })
  }

  function setUserOffsetMs(
    track: OffsetTrack,
    value: number,
    source: LyricOffsetSource | null = lyricOffsetSourceFor(track),
  ) {
    const key = lyricUserOffsetStorageKey(track)
    if (!key) return
    const delta = clampLyricOffsetMs(value)

    // 写回 syncPayload.userLyricOffsetMs, 对齐 Android SongItem 字段, 供同步上传
    const player = usePlayerStore()
    const current = player.currentTrack
    const sameTrack = current && lyricUserOffsetStorageKey(current) === key
    // 没在播放的歌，歌单里的那一份不会改，记成 0 的话同步又会换成它
    const hadOffset = !!sameTrack && getUserOffsetMs(track) !== 0
    if (sameTrack && current) player.patchCurrentTrackSyncPayload(withUpdatedUserOffsetPayload(current.syncPayload, delta))
    const edited = sameTrack && player.currentTrack ? editedOnly(player.currentTrack, ['userLyricOffsetMs']) : null
    writeLocalOffset(key, delta, hadOffset, edited)
    updateMeta((meta) => {
      if (delta !== 0) {
        meta[key] = { source: source ?? 'none' }
      } else if (sameTrack) {
        forgetMeta(meta, key)
      } else {
        // 只有当前曲目的载荷会被改写，别的歌载荷里还留着旧 delta
        meta[key] = { source: source ?? 'none', zeroedPayload: clampLyricOffsetMs(readSyncedUserOffsetMs(track)) }
      }
    })
  }

  /** 有效偏移 = 默认（见 offsetSourceFor）+ 逐曲 delta, 供歌词渲染与界面显示 */
  function effectiveOffsetMs(track: OffsetTrack): number {
    return defaultOffsetMs(offsetSourceFor(track)) + getUserOffsetMs(track)
  }

  /** 按绝对值设置这首歌的偏移：改按正在显示的歌词来源计 delta，等于它的默认时即恢复跟随默认 */
  function setEffectiveOffsetMs(track: OffsetTrack, absoluteMs: number) {
    const source = lyricOffsetSourceFor(track)
    setUserOffsetMs(track, Math.round(absoluteMs) - defaultOffsetMs(source), source)
  }

  /** 同步把其它设备胜出的逐曲偏移写进了数据库，换成数据库里的新映射（不再回写） */
  function replaceFromSync(map: Record<string, number>) {
    const next = sanitizeOffsets(map)
    for (const [key, change] of unsaved) {
      // 数据库里已经不是换算之前的值，是同步换过的，听它的；还没写进去的手动调整要留着
      if (change.from !== null && next[key] !== change.from) unsaved.delete(key)
      else next[key] = change.to
    }
    offsets.value = next
    // 恢复了默认的歌和在本机归零一样，不再固定按调整时的来源算
    const reset = Object.keys(next).filter(key => next[key] === 0 && metaOf(key))
    if (reset.length) updateMeta((meta) => { for (const key of reset) forgetMeta(meta, key) })
  }

  // 系统默认变化时, 对"来源匹配且已手动调过"的歌曲 rebase, 保持绝对时序不变
  function rebaseSource(source: LyricOffsetSource, prevDefault: number, newDefault: number) {
    if (prevDefault === newDefault) return
    const next = { ...offsets.value }
    let changed = false
    for (const key of Object.keys(next)) {
      const recorded = metaOf(key)?.source ?? inferredSongSource(key)
      const songSource = recorded === 'none' ? inferredSongSource(key) : recorded
      const delta = next[key]
      if (!shouldRebaseLyricOffset(songSource === 'none' ? null : songSource, source, delta)) continue
      // 换算成 0 也要记着：播放队列和播放历史里的副本还带着旧偏移
      next[key] = clampLyricOffsetMs(rebaseLyricUserOffsetMs(delta, prevDefault, newDefault))
      // 只送换算过的，这里的其余几首可能比数据库里的旧
      const waiting = unsaved.get(key)
      if (waiting) waiting.to = next[key]
      else unsaved.set(key, { from: Math.round(delta), to: next[key] })
      changed = true
    }
    if (!changed) {
      // 换算成 0 以后没存上的，再改默认时不用再换算，也要补写
      if (unsaved.size > 0) void saveRebased()
      return
    }
    offsets.value = next
    if (preloadedUserData()) void saveRebased()
    else writeStored(next)
  }

  // 读入磁盘设置（hydration）时只更新基线；之后用户改默认才 rebase。
  // 守卫看 isHydrated 本身：读入的值与默认相同时不会触发变化，不能靠「第一次变化」来判断
  for (const source of LYRIC_OFFSET_SOURCES) {
    const key = SETTING_KEYS[source]
    let last = settings[key]
    watch(
      () => [settings.isHydrated, settings[key]] as const,
      ([hydrated, next], [wasHydrated]) => {
        const previous = last
        last = next
        if (hydrated && wasHydrated) rebaseSource(source, previous, next)
      },
    )
  }

  return {
    offsets,
    getUserOffsetMs,
    setUserOffsetMs,
    clearLocalUserOffset,
    shouldResetOffsetForMatch,
    replaceFromSync,
    offsetSourceFor,
    offsetSourceIsGuessed,
    defaultOffsetMs,
    effectiveOffsetMs,
    setEffectiveOffsetMs,
    rebaseSource,
  }
})
