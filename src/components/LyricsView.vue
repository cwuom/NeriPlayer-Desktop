<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { DomLyricPlayer, type LyricLineMouseEvent } from '@amll-core/lyric-player/dom/index.ts'
import type {
  LyricLine as AmllLyricLine,
  LyricWord as AmllLyricWord,
} from '@amll-core/interfaces.ts'
import type {
  LyricLine as PlayerLyricLine,
  LyricWord as PlayerLyricWord,
} from '@/stores/player'
import { cancelFrame, scheduleFrame } from '@/utils/frameLoop'
import { useSettingsStore } from '@/stores/settings'
import { useI18n } from 'vue-i18n'
import { afterPageLeaves } from '@/modules/layout/afterPageLeaves'
import { visibleLyricTranslation } from '@/modules/lyrics/lyricsFormat'
import { LineSizes } from '@/modules/lyrics/lineSizes'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import LyricShareDialog from '@/components/LyricShareDialog.vue'
import {
  createContextMenuItem,
  type ContextMenuActionItem,
  type ContextMenuItem,
} from '@/utils/contextMenu'

const settings = useSettingsStore()
const { t } = useI18n()

const props = withDefaults(defineProps<{
  lyrics: PlayerLyricLine[]
  /** 传读取函数时只有本组件逐帧跟随，父组件不必因播放时间变化每帧重渲染 */
  currentTimeMs: number | (() => number)
  previewTimeMs?: number | null
  isPlaying: boolean
  lyricOffsetMs?: number
  seekSeq?: number
  /** Suspended while a full-screen overlay covers the lyrics in low performance mode
   * (the per-word masks and inline blur are recomputed every frame) */
  suspended?: boolean
}>(), {
  currentTimeMs: 0,
  previewTimeMs: null,
  isPlaying: false,
  lyricOffsetMs: undefined,
  seekSeq: 0,
  suspended: false,
})

const emit = defineEmits<{ seek: [timeMs: number] }>()

/** 歌词分享弹窗：右键菜单打开，勾选要导出的句子 */
const shareOpen = ref(false)
const shareLineIndex = ref(-1)
const shareLines = computed(() => props.lyrics.map((line, index) => ({
  index,
  text: displayText(line),
  translation: visibleLyricTranslation(line),
  roman: line.roman?.trim() || (line.words ?? []).map(word => (word as RichPlayerLyricWord).romanWord?.trim()).filter(Boolean).join(' '),
})))

const hostRef = ref<HTMLDivElement>()
const isLayoutReady = ref(false)
const displayControlsHidden = ref(false)
let lyricPlayer: DomLyricPlayer | null = null
let lineSizes = new LineSizes<DomLyricPlayer['currentLyricGroups'][number]>()
let rafId = 0
let layoutFrameId = 0
let layoutSyncToken = 0
let fontCheckTimer: ReturnType<typeof setTimeout> | undefined
let lastFrameAt = 0
let lastSyncedTime = Number.NaN
let lastFeedAt = 0
let needsForegroundSync = false
let resizeObserver: ResizeObserver | null = null
let lastHostWidth = 0
let lastHostHeight = 0
let idleDeadline = 0
let wakeTarget: HTMLElement | null = null
let loadedTimelineKey: string | null = null

const SPLIT_WHITESPACE_RE = /(\s+)/
const WHITESPACE_RE = /\s/g
const AMLL_WORD_FADE_WIDTH = 0.5
const LAYOUT_SETTLE_PASSES = 4
const LAYOUT_SETTLE_MAX_PASSES = 8
const SIZE_EPSILON = 0.5
const FONT_CHECK_INTERVAL_MS = 100
// 覆盖 AMLL 弹簧（posY/scale）从任意位移收敛所需的时长
const IDLE_FRAME_GRACE_MS = 2500
const WAKE_EVENTS = ['wheel', 'pointerdown', 'touchstart', 'keydown'] as const
// 播放中后端插值时钟每帧都变，逐帧 setCurrentTime 会让 AMLL 每帧重算整棵歌词状态树；
// 30ms 粒度下行切换/逐字误差不可感知，弹簧与词遮罩动画各自走时钟，不受喂入频率影响
const TIME_FEED_INTERVAL_MS = 30

interface PlayerRubyWord {
  startMs: number
  durationMs: number
  text: string
}

type RichPlayerLyricWord = PlayerLyricWord & {
  romanWord?: string
  obscene?: boolean
  ruby?: PlayerRubyWord[]
}

const translations = computed(() => props.lyrics.map(visibleLyricTranslation))
const hasTranslation = computed(() => translations.value.some(Boolean))
const translationNotice = ref(false)
const hasRomanization = computed(() => props.lyrics.some(line =>
  line.roman?.trim() || line.words?.some(word => (word as RichPlayerLyricWord).romanWord?.trim()),
))

const offsetMs = computed(() => {
  // 必须由上层传入有效偏移; 不再回退到网易云全局默认,
  // 否则 YouTube/B站/本地在漏传时会被错误套上 +1000ms
  if (typeof props.lyricOffsetMs === 'number' && Number.isFinite(props.lyricOffsetMs)) {
    return props.lyricOffsetMs
  }
  return 0
})

const effectiveTimeMs = computed(() => {
  if (props.previewTimeMs != null) return props.previewTimeMs
  return typeof props.currentTimeMs === 'function' ? props.currentTimeMs() : props.currentTimeMs
})

const amllTimeMs = computed(() => Math.max(0, effectiveTimeMs.value + offsetMs.value))

const currentLineIndex = computed(() => {
  let left = 0, right = props.lyrics.length
  while (left < right) {
    const middle = (left + right) >>> 1
    if (props.lyrics[middle]!.startMs <= amllTimeMs.value) left = middle + 1
    else right = middle
  }
  return left - 1
})
const currentTranslation = computed(() => {
  const index = currentLineIndex.value
  const line = props.lyrics[index]
  if (!line || (line.durationMs > 0 && amllTimeMs.value >= line.startMs + line.durationMs)) return ''
  return translations.value[index] ?? ''
})

/** Toggle source-provided translations and explain gaps without changing playback time. */
function toggleTranslation() {
  settings.showTranslation = !settings.showTranslation
  translationNotice.value = settings.showTranslation && !currentTranslation.value
}

watch([currentLineIndex, () => props.lyrics], () => {
  translationNotice.value = false
})
watch(() => settings.showTranslation, enabled => { if (!enabled) translationNotice.value = false })

function displayText(line: PlayerLyricLine): string {
  if (line.text) return line.text
  return (line.words || []).map(word => word.text).join('')
}

function hasWordTiming(line: PlayerLyricLine): boolean {
  return (line.words || []).some(word => word.durationMs > 0)
}

function normalizeWordTimings(line: PlayerLyricLine): PlayerLyricWord[] {
  const words = line.words || []
  const timedWords = words.filter(word => word.durationMs > 0)
  if (timedWords.length === 0) return words

  const lineStart = line.startMs
  const firstWordStart = Math.min(...timedWords.map(word => word.startMs))
  // 对齐 Android normalizeSyllableTimes: 仅以首词早于行起点判定相对时间轴, 去掉
  // lastWordEnd<=duration 上限, 否则词轨略超行长会被误判为绝对导致逐字跑偏（LY-5）
  const usesRelativeTime = firstWordStart < lineStart - 250

  if (!usesRelativeTime) return words

  return words.map(word => ({
    ...word,
    startMs: lineStart + word.startMs,
  }))
}

function restoreWhitespaceFromLineText(
  words: PlayerLyricWord[],
  lineText: string,
): PlayerLyricWord[] {
  if (!lineText || !/\s/.test(lineText) || words.some(word => /\s/.test(word.text))) {
    return words
  }

  const compactWords = words.map(word => word.text).join('').replace(/\s+/g, '')
  const compactLine = lineText.replace(/\s+/g, '')
  if (compactWords !== compactLine) return words

  const restored: PlayerLyricWord[] = []
  let cursor = 0

  for (const word of words) {
    const nextIndex = lineText.indexOf(word.text, cursor)
    if (nextIndex < 0) return words

    const between = lineText.slice(cursor, nextIndex)
    if (between) {
      if (between.trim()) return words
      restored.push({
        startMs: word.startMs,
        durationMs: 0,
        text: between,
      })
    }

    restored.push({
      ...word,
      text: lineText.slice(nextIndex, nextIndex + word.text.length),
    })
    cursor = nextIndex + word.text.length
  }

  const tail = lineText.slice(cursor)
  if (tail) {
    if (tail.trim()) return words
    const lastWord = words[words.length - 1]
    restored.push({
      startMs: lastWord ? lastWord.startMs + lastWord.durationMs : 0,
      durationMs: 0,
      text: tail,
    })
  }

  return restored
}

function splitWhitespaceAtoms(words: PlayerLyricWord[]): PlayerLyricWord[] {
  const result: RichPlayerLyricWord[] = []

  for (const word of words) {
    const richWord = word as RichPlayerLyricWord
    if (!word.text || !/\s/.test(word.text) || !word.text.trim() || (richWord.ruby?.length ?? 0) > 0) {
      result.push(word)
      continue
    }

    const parts = word.text.split(SPLIT_WHITESPACE_RE).filter(part => part.length > 0)
    const totalLength = word.text.replace(WHITESPACE_RE, '').length || 1
    const timePerUnit = word.durationMs / totalLength
    let currentOffset = 0

    for (const part of parts) {
      const startMs = word.startMs + currentOffset * timePerUnit
      if (!part.trim()) {
        result.push({
          startMs,
          durationMs: 0,
          text: part,
          obscene: richWord.obscene,
        })
        continue
      }

      const durationMs = part.length * timePerUnit
      result.push({
        startMs,
        durationMs,
        text: part,
        romanWord: richWord.romanWord,
        obscene: richWord.obscene,
      })
      currentOffset += part.length
    }
  }

  return result
}

function toAmllWord(word: PlayerLyricWord): AmllLyricWord {
  const richWord = word as RichPlayerLyricWord
  const startTime = Math.max(0, Math.round(word.startMs))
  const endTime = Math.max(startTime, Math.round(word.startMs + word.durationMs))
  const amllWord: AmllLyricWord = {
    word: word.text,
    startTime,
    endTime,
  }
  if (richWord.romanWord && settings.showRomanization) amllWord.romanWord = richWord.romanWord
  if (richWord.obscene != null) amllWord.obscene = richWord.obscene
  if (richWord.ruby?.length) {
    amllWord.ruby = richWord.ruby.map(ruby => {
      const rubyStartTime = Math.max(0, Math.round(ruby.startMs))
      return {
        word: ruby.text,
        startTime: rubyStartTime,
        endTime: Math.max(rubyStartTime, Math.round(ruby.startMs + ruby.durationMs)),
      }
    })
  }
  return amllWord
}

function buildTimedWords(line: PlayerLyricLine): AmllLyricWord[] {
  if (!hasWordTiming(line)) return []

  const lineText = displayText(line)
  const normalizedWords = normalizeWordTimings(line)
  const restoredWords = restoreWhitespaceFromLineText(normalizedWords, lineText)
  return splitWhitespaceAtoms(restoredWords)
    .filter(word => word.text.length > 0)
    .map(toAmllWord)
}

/** Adapt one lyric row to AMLL timing and the effective translation/romanization preferences. */
function toAmllLine(line: PlayerLyricLine): AmllLyricLine {
  const startTime = Math.max(0, Math.round(line.startMs))
  const fallbackEndTime = Math.max(startTime + 1, Math.round(line.startMs + line.durationMs))
  // 关闭高级歌词动画时整行一次性显示：把逐字时间轴折叠成单个词
  const timedWords = settings.advancedLyrics ? buildTimedWords(line) : []
  const words = timedWords.length > 0
    ? timedWords
    : [{
        word: displayText(line),
        startTime,
        endTime: fallbackEndTime,
      }]
  const endTime = Math.max(
    fallbackEndTime,
    ...words.map(word => word.endTime),
    startTime + 1,
  )

  return {
    words,
    translatedLyric: settings.showTranslation ? visibleLyricTranslation(line) : '',
    romanLyric: settings.showRomanization ? (line.roman || '') : '',
    startTime,
    endTime,
    isBG: false,
    isDuet: false,
  }
}

function buildAmllLines(): AmllLyricLine[] {
  return props.lyrics.map(toAmllLine)
}

function syncCurrentTime(forceSeek = false): void {
  if (!lyricPlayer) return
  const time = Math.max(0, Math.round(amllTimeMs.value))
  const drift = Math.abs(time - lastSyncedTime)
  if (!forceSeek && drift < 1) return
  // 只有真正的跳转（>500ms）才强制 seek。插值时钟被后端位置事件小幅
  // 回拉是常态（缓冲、事件节流都会造成 100ms 级摆动），80ms 就强跳的话
  // 每次回拉歌词都猛抖一下——「一抖一抖」就是它。500ms 以内直接喂时间，
  // AMLL 按连续播放自行平滑，行切换粒度是秒级，不会因此卡错行。
  if (!forceSeek && drift >= 500) forceSeek = true

  const now = performance.now()
  if (!forceSeek && props.isPlaying && now - lastFeedAt < TIME_FEED_INTERVAL_MS) return
  lastFeedAt = now

  lyricPlayer.setCurrentTime(time, forceSeek)
  lastSyncedTime = time
  if (!props.isPlaying) wakeFrameLoop()
}

function syncPlayState(): void {
  if (!lyricPlayer) return
  if (props.isPlaying) lyricPlayer.resume()
  else lyricPlayer.pause()
  wakeFrameLoop()
}

function syncLyricOptions(): void {
  if (!lyricPlayer) return
  lyricPlayer.setEnableBlur(settings.lyricBlur)
  lyricPlayer.setBlurAmount(settings.lyricBlurAmount)
  lyricPlayer.setWordFadeWidth(settings.advancedLyrics ? AMLL_WORD_FADE_WIDTH : 0)
  wakeFrameLoop()
}

function lyricTimelineKey(lines: PlayerLyricLine[]): string {
  return lines.map(line => line.startMs).join(',')
}

function reloadLyrics(): void {
  if (!lyricPlayer) return
  // 换了一首（时间轴不同）才先隐藏等排版落定；同一份时间轴补上音译、翻译、逐字，
  // 或切换显示选项时原地重排，不让整屏歌词闪一下
  const timelineKey = lyricTimelineKey(props.lyrics)
  const isNewTimeline = timelineKey !== loadedTimelineKey
  loadedTimelineKey = timelineKey
  const time = Math.max(0, Math.round(amllTimeMs.value))
  lyricPlayer.setLyricLines(buildAmllLines(), time)
  lyricPlayer.setCurrentTime(time, true)
  lyricPlayer.update(0)
  lastSyncedTime = time
  syncLyricOptions()
  syncPlayState()
  // 新建的行起始在屏幕外，原地重排要在这一帧就摆好位置
  if (!isNewTimeline && isLayoutReady.value) forceLayoutAtCurrentTime()
  scheduleLayoutSync(isNewTimeline || !isLayoutReady.value)
}

/// 右键菜单：主路径走 AMLL 的 line-contextmenu 事件直接拿 lineIndex；
/// 命中行间空隙时兜底用行容器（currentLyricGroups[i].element）的纵坐标反查
/// 最近一行。不再按叶子节点文本反查——逐字歌词下叶子是单字/单词 span，
/// 文本永远不等于整行，旧算法恒失配
const lyricMenu = ref<{ show: boolean; x: number; y: number; index: number }>({
  show: false, x: 0, y: 0, index: -1,
})

function resolveLineIndexAt(clientY: number): number {
  if (!lyricPlayer) return -1
  const groups = lyricPlayer.currentLyricGroups
  const lineCount = Math.min(groups.length, props.lyrics.length)

  let bestIndex = -1
  let bestDistance = Number.POSITIVE_INFINITY
  for (let index = 0; index < lineCount; index++) {
    const element = groups[index]?.element
    // 虚拟化滚动会把视野外的行容器移出 DOM，跳过拿不到几何信息的行
    if (!element || !element.isConnected) continue
    const rect = element.getBoundingClientRect()
    if (rect.height <= 0) continue
    const distance = Math.abs(clientY - (rect.top + rect.height / 2))
    if (distance >= bestDistance) continue
    bestDistance = distance
    bestIndex = index
  }
  return bestIndex
}

function onDisplayControlsContextMenu(event: MouseEvent): void {
  lyricMenu.value = { show: true, x: event.clientX, y: event.clientY, index: -1 }
}

function onLyricContextMenu(event: MouseEvent): void {
  const index = resolveLineIndexAt(event.clientY)
  if (index < 0 && !hasTranslation.value && !hasRomanization.value) return
  event.preventDefault()
  lyricMenu.value = { show: true, x: event.clientX, y: event.clientY, index }
}

function onLineContextMenu(event: Event): void {
  const lineEvent = event as LyricLineMouseEvent
  const index = lineEvent.lineIndex
  if (index < 0 || index >= props.lyrics.length) return
  // preventDefault 经 AMLL 映射回原生事件抑制系统菜单；
  // stopPropagation 阻止冒泡到宿主的兜底 contextmenu，避免二次开菜单
  lineEvent.preventDefault()
  lineEvent.stopPropagation()
  lyricMenu.value = { show: true, x: lineEvent.clientX, y: lineEvent.clientY, index }
}

const lyricMenuItems = computed<ContextMenuItem[]>(() => {
  const items: ContextMenuItem[] = lyricMenu.value.index >= 0 ? [
    createContextMenuItem(t('lyrics.copy_line'), { id: 'copy-line', icon: 'content_copy' }),
    createContextMenuItem(t('lyrics.copy_all'), { id: 'copy-all', icon: 'copy_all' }),
    createContextMenuItem(t('lyrics.select_lines'), { id: 'select-lines', icon: 'checklist' }),
    createContextMenuItem(t('lyrics.seek_here'), { id: 'seek', icon: 'play_arrow' }),
  ] : []
  if (hasTranslation.value || hasRomanization.value) {
    items.push(displayControlsHidden.value
      ? createContextMenuItem(t('lyrics.show_display_controls'), { id: 'show-display-controls', icon: 'visibility' })
      : createContextMenuItem(t('lyrics.hide_display_controls'), { id: 'hide-display-controls', icon: 'visibility_off' }))
  }
  return items
})

async function handleLyricMenuClick(item: ContextMenuActionItem): Promise<void> {
  const index = lyricMenu.value.index
  lyricMenu.value.show = false
  if (item.id === 'select-lines') {
    shareLineIndex.value = index
    shareOpen.value = true
    return
  }
  if (item.id === 'hide-display-controls') {
    displayControlsHidden.value = true
    return
  }
  if (item.id === 'show-display-controls') {
    displayControlsHidden.value = false
    return
  }
  const line = props.lyrics[index]
  if (!line) return

  if (item.id === 'seek') {
    emit('seek', Math.max(0, Math.round(line.startMs)))
    return
  }
  const text = item.id === 'copy-all'
    ? props.lyrics.map((entry) => displayText(entry)).filter(Boolean).join('\n')
    : displayText(line)
  if (!text) return
  try {
    await writeText(text)
  } catch {
    // 剪贴板不可用时静默失败，复制不是关键路径
  }
}

function onLineClick(event: Event): void {
  const lineEvent = event as LyricLineMouseEvent
  if (!lyricPlayer || lineEvent.lineIndex < 0) return

  const line = lyricPlayer.getLyricLines()[lineEvent.lineIndex]
  if (!line) return

  lineEvent.preventDefault()
  lyricPlayer.resetScroll()
  emit('seek', Math.max(0, Math.round(line.startTime - offsetMs.value)))
}

/// 暂停时没有逐字/间奏动画需要推进，只剩弹簧收尾；收尾后停表，
/// 避免暂停挂机时每帧重写所有可见行的样式。布局、滚动、交互会再唤醒
function wakeFrameLoop(): void {
  idleDeadline = performance.now() + IDLE_FRAME_GRACE_MS
  startFrameLoop()
}

function syncForeground(): void {
  if (document.hidden || !lyricPlayer) return
  // 等播放时钟的恢复帧先校准位置，再重置当前行的逐字动画
  needsForegroundSync = true
  stopFrameLoop()
  wakeFrameLoop()
}

function onVisibilityChange(): void {
  if (document.hidden) stopFrameLoop()
  else syncForeground()
}

function startFrameLoop(): void {
  if (rafId || document.hidden || props.suspended) return
  lastFrameAt = performance.now()
  // Runs on the shared frame loop: the same rAF as the background shader and the waveform,
  // which is where low performance mode caps the frame rate
  rafId = scheduleFrame(function tick(now) {
    const delta = Math.min(64, now - lastFrameAt)
    lastFrameAt = now
    if (needsForegroundSync) {
      needsForegroundSync = false
      syncCurrentTime(true)
      syncPlayState()
    }
    lyricPlayer?.update(delta)
    if (!props.isPlaying && now >= idleDeadline) {
      rafId = 0
      return
    }
    rafId = scheduleFrame(tick)
  })
}

// Restart after the overlay closes and let the first frame resync the position, which may
// have moved far ahead while the loop was suspended
watch(() => props.suspended, suspended => {
  if (suspended) stopFrameLoop()
  else syncForeground()
})

function stopFrameLoop(): void {
  if (!rafId) return
  cancelFrame(rafId)
  rafId = 0
}

function cancelLayoutSync(): void {
  if (layoutFrameId) cancelAnimationFrame(layoutFrameId)
  layoutFrameId = 0
  layoutSyncToken += 1
  clearTimeout(fontCheckTimer)
  fontCheckTimer = undefined
}

function syncPlayerElementSize(): boolean {
  if (!lyricPlayer) return false
  const playerElement = lyricPlayer.getElement()
  const width = playerElement.clientWidth || hostRef.value?.clientWidth || 0
  const height = playerElement.clientHeight || hostRef.value?.clientHeight || 0

  if (width > 0) lyricPlayer.size[0] = width
  if (height > 0) lyricPlayer.size[1] = height

  return width > 0 && height > 0
}

function syncMountedGroupSizes(refreshMasks = false): boolean {
  if (!lyricPlayer) return false
  let changed = false

  for (const group of lyricPlayer.currentLyricGroups) {
    const element = group.element
    if (!element.parentElement) continue

    const width = element.clientWidth
    const height = element.clientHeight
    if (width <= 0 || height <= 0) continue

    const previous = lyricPlayer.lyricGroupSize.get(group)
    if (
      refreshMasks ||
      !previous ||
      Math.abs(previous[0] - width) > SIZE_EPSILON ||
      Math.abs(previous[1] - height) > SIZE_EPSILON
    ) {
      const nextSize: [number, number] = [width, height]
      lyricPlayer.lyricGroupSize.set(group, nextSize)
      group.onLineSizeChange(nextSize)
      changed = true
    }
  }

  return changed
}

function forceLayoutAtCurrentTime(refreshMasks = false): boolean {
  if (!lyricPlayer) return false
  const hasPlayerSize = syncPlayerElementSize()
  lineSizes.estimate(lyricPlayer.currentLyricGroups, lyricPlayer.size)
  const time = Math.max(0, Math.round(amllTimeMs.value))

  lyricPlayer.setCurrentTime(time, true)
  const changedBeforeLayout = syncMountedGroupSizes(refreshMasks)
  void lyricPlayer.calcLayout(true, true)
  lyricPlayer.update(0)
  const changedAfterLayout = syncMountedGroupSizes(refreshMasks)

  if (changedBeforeLayout || changedAfterLayout) {
    void lyricPlayer.calcLayout(true, true)
    lyricPlayer.update(0)
  }

  lastSyncedTime = time
  return hasPlayerSize
}

function finishLayoutSync(token: number): void {
  if (!lyricPlayer || token !== layoutSyncToken) return
  const settledTime = Math.max(0, Math.round(amllTimeMs.value))

  lyricPlayer.setCurrentTime(settledTime, true)
  forceLayoutAtCurrentTime()
  lyricPlayer.setCurrentTime(settledTime, false)
  syncPlayState()
  lyricPlayer.update(0)
  lastSyncedTime = settledTime
  isLayoutReady.value = true
}

// 字体按片加载，打开歌词时常有新的片还没到。这时不能等 document.fonts.ready：WebKitGTK 又开始加载字体后，
// status 变回 loading，ready 却还是早已兑现的那一个，等到的回调再排版、再等，微任务接连不断，页面就此卡死。
// 它也不派发 loadingdone，所以隔一会儿看一次 status。已经在等就接着等，字体在几轮排版之间到齐时也不会漏掉
function scheduleFontReadyLayout(): void {
  if (fontCheckTimer || !document.fonts || document.fonts.status === 'loaded') return

  fontCheckTimer = setTimeout(() => {
    fontCheckTimer = undefined
    if (document.fonts.status === 'loaded') scheduleLayoutSync(false, true)
    else scheduleFontReadyLayout()
  }, FONT_CHECK_INTERVAL_MS)
}

function onFontsLoaded(): void {
  // 首次使用的字体可能在下一帧排版后才开始加载
  scheduleLayoutSync(false, true)
}
/// hide：新歌词首次排版时先隐藏，避免行从屏幕外飞入；缩放、字号等重排保持可见
function scheduleLayoutSync(hide = false, refreshMasks = false): void {
  if (!lyricPlayer) return
  if (layoutFrameId) cancelAnimationFrame(layoutFrameId)

  const token = layoutSyncToken + 1
  layoutSyncToken = token
  if (hide) isLayoutReady.value = false
  wakeFrameLoop()
  let pass = 0

  const runPass = () => {
    layoutFrameId = requestAnimationFrame(() => {
      layoutFrameId = 0
      if (!lyricPlayer || token !== layoutSyncToken) return

      pass += 1
      const hasPlayerSize = forceLayoutAtCurrentTime(refreshMasks && pass === 1)
      const needsMorePasses =
        pass < LAYOUT_SETTLE_PASSES ||
        (!hasPlayerSize && pass < LAYOUT_SETTLE_MAX_PASSES)

      if (needsMorePasses) runPass()
      else finishLayoutSync(token)
      // 排版时才用到的字体这时才开始加载
      scheduleFontReadyLayout()
    })
  }

  runPass()
  scheduleFontReadyLayout()
}

function startResizeObserver(): void {
  if (!hostRef.value || typeof ResizeObserver === 'undefined') return

  resizeObserver = new ResizeObserver(entries => {
    const entry = entries[0]
    if (!entry) return

    const width = entry.contentRect.width
    const height = entry.contentRect.height
    if (width <= 0 || height <= 0) return

    const hasSizeChanged =
      Math.abs(width - lastHostWidth) > SIZE_EPSILON ||
      Math.abs(height - lastHostHeight) > SIZE_EPSILON
    lastHostWidth = width
    lastHostHeight = height

    if (hasSizeChanged) scheduleLayoutSync()
  })
  resizeObserver.observe(hostRef.value)
}

function stopResizeObserver(): void {
  resizeObserver?.disconnect()
  resizeObserver = null
}

function mountLyricPlayer(): void {
  if (!hostRef.value || lyricPlayer) return

  lyricPlayer = new DomLyricPlayer()
  lineSizes = new LineSizes()
  lyricPlayer.lyricGroupSize = lineSizes
  // AMLL 默认把每行开始时间最多提前 600ms，行会在唱到之前就高亮滚动；
  // Android 按原始时间轴切行，偏移量也是按原始时间轴标定的
  lyricPlayer.setOptimizeOptions({ tryAdvanceStartTime: false })
  lyricPlayer.addEventListener('line-click', onLineClick as EventListener)
  lyricPlayer.addEventListener('line-contextmenu', onLineContextMenu as EventListener)
  hostRef.value.appendChild(lyricPlayer.getElement())
  wakeTarget = hostRef.value
  for (const type of WAKE_EVENTS) {
    wakeTarget.addEventListener(type, wakeFrameLoop, { passive: true })
  }
  document.addEventListener('visibilitychange', onVisibilityChange)
  document.fonts?.addEventListener?.('loadingdone', onFontsLoaded)
  window.addEventListener('focus', syncForeground)

  startResizeObserver()
  reloadLyrics()
}

// 建歌词行、量行高都很重。播放页展开时先让页面画出来、滑动交给合成器（见 playOncePainted），歌词随后补上
let mountFrame = 0
let mountTimer: ReturnType<typeof setTimeout> | undefined

onMounted(() => {
  mountFrame = requestAnimationFrame(() => {
    mountFrame = requestAnimationFrame(() => { mountTimer = setTimeout(mountLyricPlayer) })
  })
})

onUnmounted(() => {
  cancelAnimationFrame(mountFrame)
  clearTimeout(mountTimer)
  document.removeEventListener('visibilitychange', onVisibilityChange)
  document.fonts?.removeEventListener?.('loadingdone', onFontsLoaded)
  window.removeEventListener('focus', syncForeground)
  stopFrameLoop()
  cancelLayoutSync()
  stopResizeObserver()
  for (const type of WAKE_EVENTS) {
    wakeTarget?.removeEventListener(type, wakeFrameLoop)
  }
  wakeTarget = null
  if (!lyricPlayer) return

  lyricPlayer.removeEventListener('line-click', onLineClick as EventListener)
  lyricPlayer.removeEventListener('line-contextmenu', onLineContextMenu as EventListener)
  // 收起播放页时歌词停在最后一刻，跟着页面一起滑下去
  const leaving = lyricPlayer
  lyricPlayer = null
  leaving.pause()
  afterPageLeaves(() => leaving.dispose())
})

watch(() => props.lyrics, () => {
  reloadLyrics()
}, { deep: false })

watch(() => settings.advancedLyrics, () => {
  reloadLyrics()
})

watch(() => settings.lyricEmphasisThresholdMs, () => {
  // 等 CSS 阈值更新后再重建词动画，保持播放时间不变
  reloadLyrics()
}, { flush: 'post' })

watch([() => settings.showTranslation, () => settings.showRomanization], () => {
  reloadLyrics()
})

watch([() => settings.lyricBlur, () => settings.lyricBlurAmount], () => {
  syncLyricOptions()
})

watch([
  () => settings.lyricFontScale,
  () => settings.lyricTranslationScale,
  () => settings.lyricFontFamily,
  () => settings.uiScale,
], () => {
  scheduleLayoutSync(false, true)
}, { flush: 'post' })

watch(() => props.isPlaying, () => {
  syncPlayState()
})

watch(amllTimeMs, (time, oldTime) => {
  const isPreviewing = props.previewTimeMs != null
  const isLargeJump = oldTime !== undefined && Math.abs(time - oldTime) > 1000
  const forceSeek = isPreviewing || isLargeJump
  syncCurrentTime(forceSeek)
})

watch(() => props.seekSeq, (seq, oldSeq) => {
  if (seq === oldSeq) return
  syncCurrentTime(true)
})
</script>

<template>
  <div class="lyrics-view" :style="{
    '--lyric-font-scale': settings.lyricFontScale,
    '--lyric-translation-scale': settings.lyricTranslationScale,
  }">
    <div
      ref="hostRef"
      class="lyrics-scroll"
      :class="{
        'lyrics-scroll--ready': isLayoutReady,
      }"
      :style="{
        '--amll-lp-emphasis-threshold-ms': settings.lyricEmphasisThresholdMs,
      }"
      @contextmenu="onLyricContextMenu"
    />
    <div
      v-if="!displayControlsHidden && (hasTranslation || hasRomanization)"
      class="lyrics-display-controls"
      role="group"
      :aria-label="t('settings.lyrics')"
      @contextmenu.prevent.stop="onDisplayControlsContextMenu"
    >
      <button
        v-if="hasTranslation"
        type="button"
        class="lyrics-display-toggle"
        :class="{ active: settings.showTranslation }"
        :title="t(settings.showTranslation ? 'lyrics.hide_translation' : 'settings.show_translation')"
        :aria-label="t('settings.show_translation')"
        :aria-pressed="settings.showTranslation"
        @click.stop="toggleTranslation"
      >
        <!-- 开关状态由高亮和 aria-pressed 表达，文字固定，避免按钮宽度随状态跳动 -->
        <span class="material-symbols-rounded" aria-hidden="true">translate</span>
        <span>{{ t('lyrics.translation_chip') }}</span>
      </button>
      <button
        v-if="hasRomanization"
        type="button"
        class="lyrics-display-toggle"
        :class="{ active: settings.showRomanization }"
        :title="t(settings.showRomanization ? 'lyrics.hide_romanization' : 'settings.show_romanization')"
        :aria-label="t('settings.show_romanization')"
        :aria-pressed="settings.showRomanization"
        @click.stop="settings.showRomanization = !settings.showRomanization"
      >
        <span class="material-symbols-rounded" aria-hidden="true">record_voice_over</span>
        <span>{{ t('lyrics.romanization_chip') }}</span>
      </button>
      <span v-if="translationNotice" class="translation-notice" role="status">{{ t('lyrics.translation_unavailable_here') }}</span>
    </div>
  </div>
  <ContextMenu
    :open="lyricMenu.show"
    :x="lyricMenu.x"
    :y="lyricMenu.y"
    :items="lyricMenuItems"
    @update:open="lyricMenu.show = $event"
    @click="handleLyricMenuClick"
  />
  <LyricShareDialog
    v-model:open="shareOpen"
    :lines="shareLines"
    :initial-index="shareLineIndex"
  />
</template>

<style scoped lang="scss">
@use '@/styles/np-panel.scss' as np;

@mixin display-controls-shown {
  opacity: 1;
  pointer-events: auto;
  transform: translate(-50%, 0);
  transition-delay: 0s;
  @include np.glass-blur;
}

.lyrics-view {
  // 译文、音译按钮连同下方间距占的高度，歌词要在碰到它之前淡出
  --lyrics-controls-space: 50px;
  // 页面缩放会缩小 CSS 视口，补回比例以让歌词跟随整页一起缩放
  --amll-lp-font-size: calc(max(5vh * var(--app-ui-scale, 1), 2.5vw * var(--app-ui-scale, 1), 12px) * var(--lyric-font-scale, 1));
  position: relative;
  width: 100%;
  height: 100%;
  min-width: 0;
  min-height: 0;
  isolation: isolate;
}

.lyrics-display-controls {
  position: absolute;
  z-index: 3;
  bottom: 4px;
  left: 50%;
  display: flex;
  gap: 4px;
  max-width: calc(100% - 24px);
  padding: 4px;
  border: 1px solid rgba(255, 255, 255, 0.14);
  border-radius: 999px;
  // 歌词铺满时下方只有 12px，阴影再大会被切出一条边
  box-shadow: 0 2px 10px rgba(0, 0, 0, 0.14);
  opacity: 0;
  pointer-events: none;
  transform: translate(-50%, 6px);
  // 模糊只在显示时开，淡出结束后再关
  transition: opacity 180ms ease, transform 180ms ease, -webkit-backdrop-filter 0s linear 180ms, backdrop-filter 0s linear 180ms;
  @include np.panel;
  @include np.glass-tint;
}

.translation-notice {
  position: absolute;
  bottom: calc(100% + 10px);
  left: 50%;
  transform: translateX(-50%);
  width: max-content;
  max-width: min(340px, 70vw);
  padding: 8px 12px;
  border-radius: 12px;
  background: rgba(20, 20, 24, 0.9);
  color: white;
  font-size: var(--fs-12);
  line-height: 1.5;
  text-align: center;
}

.lyrics-view:hover .lyrics-display-controls {
  @include display-controls-shown;
}

.lyrics-display-controls:has(:focus-visible) {
  @include display-controls-shown;
}

.lyrics-display-toggle {
  display: flex;
  min-width: 0;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 8px 12px;
  border: 0;
  border-radius: 999px;
  background: transparent;
  color: rgba(255, 255, 255, 0.76);
  font: inherit;
  font-size: var(--fs-13);
  font-weight: 600;
  line-height: 20px;
  white-space: nowrap;
  cursor: pointer;
  transition: background 160ms ease, color 160ms ease;

  .material-symbols-rounded {
    flex-shrink: 0;
    font-size: 20px;
  }

  span:last-child {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  &:hover {
    background: rgba(255, 255, 255, 0.1);
    color: white;
  }

  &.active {
    background: rgba(255, 255, 255, 0.16);
    color: white;
  }

  &:focus-visible {
    outline: 2px solid rgba(255, 255, 255, 0.8);
    outline-offset: 2px;
  }
}

@media (hover: none), (pointer: coarse) {
  .lyrics-display-controls {
    @include display-controls-shown;
  }
}

@media (prefers-reduced-motion: reduce) {
  .lyrics-display-controls,
  .lyrics-display-toggle {
    transition: none;
  }
}

.lyrics-scroll {
  width: 100%;
  height: 100%;
  overflow: hidden;
  position: relative;
  text-align: left;
  color: white;
  /* 底部提前淡出，避免歌词贴底难读，也不从译文、音译按钮后面透出来 */
  mask-image: linear-gradient(
    to bottom,
    transparent 0%,
    black 10%,
    black 72%,
    transparent min(94%, calc(100% - var(--lyrics-controls-space) - 8px))
  );
  -webkit-mask-image: linear-gradient(
    to bottom,
    transparent 0%,
    black 10%,
    black 72%,
    transparent min(94%, calc(100% - var(--lyrics-controls-space) - 8px))
  );
  --amll-lp-color: white;
}

:deep(.amll-lyric-player [class*="interludeDots"]) {
  z-index: 2;
}

.lyrics-scroll:not(.lyrics-scroll--ready) :deep(.amll-lyric-player) {
  visibility: hidden;
  opacity: 0 !important;
  pointer-events: none;
}

:deep(.amll-lyric-player) {
  text-align: left;
  font-family: var(--lyric-font-family, var(--font-family-default));
  font-weight: 850;
  font-variation-settings: 'wght' 850;
  -webkit-font-smoothing: antialiased;
  --amll-lp-line-width-aspect: 0.82;
}

:deep(.amll-lyric-player [class*="lyricMainLine"]) {
  font-weight: 850;
  font-variation-settings: 'wght' 850;
  // 跟随字体度量，避免固定行高让词遮罩裁掉字母下伸部
  line-height: normal;
  letter-spacing: -0.025em;
  overflow-wrap: anywhere;
}

:deep(.amll-lyric-player [class*="lyricMainLine"] > span),
:deep(.amll-lyric-player [class*="emphasizeWrapper"] > span) {
  // AMLL 给词容器各留了 1em 效果空间，宽度限制要保留这部分 padding
  box-sizing: border-box;
  max-width: calc(100% + 2em);
}

:deep(.amll-lyric-player [class*="lyricSubLine"]) {
  font-weight: 650;
  font-variation-settings: 'wght' 650;
  overflow-wrap: anywhere;
}

// AMLL 的第二个子节点固定是翻译，第三个音译节点保留原字号
:deep(.amll-lyric-player [class*="lyricSubLine"]:nth-child(2)) {
  font-size: calc(max(0.5em, 10px) * var(--lyric-translation-scale, 1));
}

</style>
