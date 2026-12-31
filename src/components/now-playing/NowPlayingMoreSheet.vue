<script setup lang="ts">
// 播放页右上角「⋮」下面的菜单（内容对齐 Android MoreOptionsSheet）。样式在 NowPlaying.global.scss，Teleport 到 body 后同样生效
import { computed, nextTick, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { LYRIC_FONT_SCALE_MAX, LYRIC_FONT_SCALE_MIN, LYRIC_FONT_SCALE_STEP, useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useAuthStore } from '@/stores/auth'
import { useRoamingStore } from '@/stores/roaming'
import { useKaraokeStore } from '@/stores/neural/karaoke'
import { AUDIO_EFFECT_PRESETS } from '@/modules/audioEffects/model'
import { biliSubtitleTarget } from '@/modules/lyrics/biliSubtitle'
import { formatLyricOffsetMs, LYRIC_OFFSET_STEP_MS } from '@/modules/lyrics/lyricOffset'
import { resolveBiliVideoSkipBvid } from '@/modules/playback/biliVideoSkip'
import { closeDesktopLyricsWindow, desktopLyricsOpen, openDesktopLyricsWindow } from '@/modules/desktopLyrics/bridge'
import { normalizeDesktopLyricsStyle } from '@/modules/desktopLyrics/style'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import AudioEffectsPanel from '../AudioEffectsPanel.vue'
import BiliSubtitleSettings from '../bilibili/BiliSubtitleSettings.vue'
import BilibiliCoverImage from '../BilibiliCoverImage.vue'
import LyricsMatchPanel from '../LyricsMatchPanel.vue'
import EditableRangeValue from '../ui/EditableRangeValue.vue'
import GlidePill from '../ui/GlidePill.vue'
import NowPlayingEncyclopedia from './NowPlayingEncyclopedia.vue'
import NowPlayingFontScaleView from './NowPlayingFontScaleView.vue'
import NowPlayingNeteasePlaylist from './NowPlayingNeteasePlaylist.vue'
import NowPlayingRoaming from '../roaming/NowPlayingRoaming.vue'
import NowPlayingTrackDetail from './NowPlayingTrackDetail.vue'
import KaraokePanel from './karaoke/KaraokePanel.vue'
import WordAlignmentToggle from './karaoke/WordAlignmentToggle.vue'
import NowPlayingDislikeArtists from './sheet/NowPlayingDislikeArtists.vue'
import NowPlayingPlaybackStats from './sheet/NowPlayingPlaybackStats.vue'
import { platformLabel } from './nowPlayingHelpers'
import { useNowPlayingSheetContext } from './sheetContext'
import { useCurrentTrackDownload } from './useCurrentTrackDownload'
import { useLyricOffsetControls } from './useLyricOffsetControls'
import { useLyricsEditing } from './useLyricsEditing'
import { useSheetResize } from './sheet/useSheetResize'
import { useTrackInfoEditing } from './useTrackInfoEditing'
import { useTrackNavigation } from './useTrackNavigation'
import { useArtistDislike } from './sheet/useArtistDislike'
import { useDialogFocus } from '@/composables/useDialogFocus'
import { useHeartbeatDislike } from '@/composables/useHeartbeatDislike'
import { useNeteasePlaylistCollection } from '@/composables/useNeteaseSyncPlaylists'
import { isImeKey } from '@/modules/shortcuts/imeKey'

const log = createLogger('now-playing')

const player = usePlayerStore()
const settings = useSettingsStore()
const toast = useToastStore()
const currentLyrics = useCurrentLyricsStore()
const auth = useAuthStore()
const roaming = useRoamingStore()
const karaoke = useKaraokeStore()
const { collecting: neteaseCollecting, currentSong: neteaseCollectSong } = useNeteasePlaylistCollection()
const { canDislike, dislikeLabel, toggleDislike, isDisliked } = useHeartbeatDislike()
const { t } = useI18n()

const context = useNowPlayingSheetContext()
const {
  showMoreSheet, hideMoreSheet, moreSheetView, moreSheetTransition, goToSubView, goBackToMain,
  commentTarget, quality, shareSong, openQualitySwitcher, openBiliVideoSkip,
  openListenTogetherFromMore, openComments, openAudioEffectsSettings,
} = context
// 搜索、编辑这类需要输入的子视图常驻（#53）：点面板外不关闭，只轻晃一下提示，用 × 或 Esc 关闭
const PERSISTENT_SHEET_VIEWS = new Set(['lyrics-fill', 'search', 'editinfo', 'lyrics-editor'])
const sheetPersistent = computed(() => PERSISTENT_SHEET_VIEWS.has(moreSheetView.value))
const sheetNudge = ref(false)
const sheetRef = ref<HTMLElement | null>(null)
const { keepTabInside } = useDialogFocus(() => player.hasPlaybackSession && showMoreSheet.value, sheetRef)

// 整个面板是同一个滚动容器：从主菜单底部点进较长的子视图时，不能停在主菜单的滚动位置
function scrollSheetToTop() {
  sheetRef.value?.scrollTo({ top: 0 })
}

// 进出子视图时菜单从原来的大小长到新的大小；宽度跟着正在显示的内容走，旧内容离场途中不会突然变宽
const { beforeSwitch: measureSheet, afterSwitch, touched: onSheetTouched } = useSheetResize(sheetRef)
const settledView = ref(moreSheetView.value)
watch(showMoreSheet, open => { if (open) void nextTick(() => { settledView.value = moreSheetView.value }) })

async function growSheet(content: Element) {
  settledView.value = moreSheetView.value
  await nextTick()
  afterSwitch(content as HTMLElement)
}

function onMoreOverlayClick() {
  if (sheetPersistent.value) sheetNudge.value = true
  else showMoreSheet.value = false
}

const { currentSource, switchableQualities, canSwitchCurrentAudioQuality, currentQualityKey, setQualityKey, currentAudioQualityLabel } = quality

const {
  lyricsEditorText, lyricsTranslationEditorText, lyricsRomanizationEditorText, lyricsEditorTab,
  openLyricsEditor, leaveLyricsEditor, applyLyricsFromEditor, clearLyricsFromEditor,
  lyricMatchTarget, lyricMatchSession, openLyricMatch, leaveLyricMatch, onLyricMatchPicked,
} = useLyricsEditing(context)
const {
  searchQuery, searchResults, isSearching, infoSearchPlatform, infoApplyCandidate, isApplyingInfo, applyInfoFields, infoSearched,
  infoSearchFailed, fieldPickerRef, openInfoSearch, selectInfoSearchPlatform, doSearch, applySearchResult, confirmApplySearchResult,
  editTitle, editArtist, editCoverUrl, openEditInfo, saveEditInfo, restoreInfo,
} = useTrackInfoEditing(context)
const {
  downloadActionIcon, downloadActionLabel, downloadActionDesc, downloadActionDisabled, handleDownloadAction,
} = useCurrentTrackDownload(showMoreSheet)
const { canViewAlbum, albumLinkLabel, primaryArtistName, canViewNeteaseArtist, openCurrentAlbum, openCurrentArtist } =
  useTrackNavigation(context)
const {
  currentLyricDefaultOffsetMs, currentLyricUserOffsetMs, currentLyricTotalOffsetMs, lyricOffsetSliderMin,
  lyricOffsetSliderMax, nudgeLyricOffset, resetLyricOffsetToDefault, currentLyricSourceLabel, lyricOffsetSummary,
} = useLyricOffsetControls()

const {
  choices: artistChoices, marked: markedArtists, waiting: artistDislikeWaiting, isMarked: isArtistMarked,
  resolveArtists, toggle: toggleArtistDislike, activate: activateArtistDislike,
} = useArtistDislike(() => player.currentTrack, songId => context.ipc.getNeteaseSongDetail(songId))
const artistDislikeNames = computed(() =>
  (markedArtists.value.length ? markedArtists.value : artistChoices.value).map(choice => choice.name).join(' / '))

// 打开菜单就先查歌手 id：手机上按 id 标记过的歌手要显示成已标记
watch([showMoreSheet, () => player.currentTrack?.id], ([open]) => {
  if (open) void resolveArtists()
}, { immediate: true })
// 选择面板里是点开时那首歌的歌手，切歌就退回主菜单
watch(() => player.currentTrack?.id, () => {
  if (moreSheetView.value === 'dislike-artists') goBackToMain()
})

function openArtistPicker() {
  // 等歌手 id 期间可能已经关掉面板或进了别的子视图
  if (showMoreSheet.value && moreSheetView.value === 'main') goToSubView('dislike-artists')
}

const canManageBiliVideoSkip = computed(() => !!player.currentTrack && !!resolveBiliVideoSkipBvid(player.currentTrack))
const canCollectToNetease = computed(() => !!neteaseCollectSong.value)
// 子视图要等主菜单离场后才挂载，这期间可能已经切歌，所以在点击这一刻记下要收藏的歌
const neteaseCollectTargetId = ref<number | null>(null)

function openNeteasePlaylistPicker() {
  if (!auth.netease.loggedIn) {
    toast.error(t('player.netease_playlist_login_required'))
    return
  }
  neteaseCollectTargetId.value = neteaseCollectSong.value?.neteaseId ?? null
  goToSubView('netease-playlist')
}

async function toggleDesktopLyrics() {
  try {
    if (desktopLyricsOpen.value) {
      await closeDesktopLyricsWindow()
    } else {
      await openDesktopLyricsWindow()
      hideMoreSheet()
    }
  } catch (error) {
    log.warn('desktop lyrics window failed:', summarizeLogError(error))
    toast.error(t('player.desktop_lyrics_failed'))
  }
}

function toggleDesktopLyricsLock() {
  settings.desktopLyrics = normalizeDesktopLyricsStyle({ ...settings.desktopLyrics, locked: !settings.desktopLyrics.locked })
}

function nudgeLyricFontScale(steps: number) {
  const next = Math.round((settings.lyricFontScale + steps * LYRIC_FONT_SCALE_STEP) / LYRIC_FONT_SCALE_STEP) * LYRIC_FONT_SCALE_STEP
  settings.lyricFontScale = Math.min(LYRIC_FONT_SCALE_MAX, Math.max(LYRIC_FONT_SCALE_MIN, Number(next.toFixed(2))))
}

// 音频效果一行直接写出当前生效的设置，都是默认时留空
const audioEffectsSummary = computed(() => {
  const parts: string[] = []
  if (player.playbackSpeed !== 1) parts.push(`${player.playbackSpeed.toFixed(2)}x`)
  if (player.vinylEffectEnabled) parts.push(t('player.vinyl_effect'))
  else if (player.playbackPitch !== 1) parts.push(`${t('player.pitch')} ${player.playbackPitch.toFixed(2)}x`)
  if (player.loudnessGainMb !== 0) parts.push(`+${(player.loudnessGainMb / 100).toFixed(1)}dB`)
  if (player.audioEffectsProfile.enabled) {
    const id = player.audioEffectsProfile.presetId
    parts.push(player.audioEffects.userPresets.find(preset => preset.id === id)?.name
      ?? (AUDIO_EFFECT_PRESETS.some(preset => preset.id === id) ? t(`dsp.presets.${id}`) : t('dsp.manual')))
  }
  return parts.join(' · ')
})

function openLyricsFill() {
  openLyricMatch('track')
}

// 正在播放页的「自动匹配核对」提示直接打开歌词匹配
defineExpose({ openLyricsFill })

const isQualitySwitching = ref(false)

async function switchQuality(key: string) {
  if (isQualitySwitching.value || !canSwitchCurrentAudioQuality.value || player.isLoadingAudio) return
  const source = currentSource.value
  const previousKey = currentQualityKey(source)
  if (!previousKey || previousKey === key) {
    showMoreSheet.value = false
    return
  }

  isQualitySwitching.value = true
  setQualityKey(source, key)
  try {
    showMoreSheet.value = false
    await player.replayWithQuality()
  } catch (e) {
    setQualityKey(source, previousKey)
    toast.error(String(e))
  } finally {
    isQualitySwitching.value = false
  }
}
</script>

<template>
  <Teleport to="body">
    <Transition name="more-sheet">
    <div v-if="player.hasPlaybackSession && showMoreSheet" class="np-more-overlay" @click="onMoreOverlayClick">
      <div
        ref="sheetRef"
        class="np-more-sheet"
        role="dialog"
        aria-modal="true"
        :aria-label="t('player.more_options')"
        tabindex="-1"
        :class="{ 'np-more-sheet--nudge': sheetNudge, 'np-more-sheet--menu': settledView === 'main', 'np-more-sheet--wide': PERSISTENT_SHEET_VIEWS.has(settledView) }"
        @click.stop
        @pointerdown.capture="onSheetTouched"
        @keydown.capture="onSheetTouched"
        @keydown.tab="keepTabInside"
        @animationend.self="sheetNudge = false"
      >
        <button
          v-if="sheetPersistent"
          type="button"
          class="np-more-close"
          :title="t('common.close')"
          :aria-label="t('common.close')"
          @click="showMoreSheet = false"
        >
          <span class="material-symbols-rounded">close</span>
        </button>

        <Transition :name="moreSheetTransition" mode="out-in" @before-leave="measureSheet" @before-enter="scrollSheetToTop" @enter="growSheet">
        <div :key="moreSheetView" class="np-more-sheet-content">

        <!-- 主菜单：最常点的几项摆成一排图标，其余按 Android MoreOptionsMainContent 的分组往下排；偏移、字号直接在行内加减 -->
        <div v-if="moreSheetView === 'main'" class="np-more-menu">
          <GlidePill selector=".np-more-list-item, .np-more-quick button" />
          <div class="np-more-quick">
            <button v-if="commentTarget" @click="openComments()">
              <span class="material-symbols-rounded">chat_bubble</span>{{ t('player.comments') }}
            </button>
            <button v-if="currentSource !== 'local'" :disabled="downloadActionDisabled" :title="downloadActionDesc" @click="handleDownloadAction">
              <span class="material-symbols-rounded">{{ downloadActionIcon }}</span>{{ downloadActionLabel }}
            </button>
            <button @click="shareSong">
              <span class="material-symbols-rounded">share</span>{{ t('player.share') }}
            </button>
            <button :title="t('listen_together.entry_desc')" @click="openListenTogetherFromMore">
              <span class="material-symbols-rounded">headphones</span>{{ t('listen_together.title') }}
            </button>
          </div>

          <!-- 歌曲信息 -->
          <div class="np-more-group">
            <button class="np-more-list-item" @click="openInfoSearch">
              <span class="material-symbols-rounded">info</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.get_info') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <button class="np-more-list-item" @click="openEditInfo">
              <span class="material-symbols-rounded">edit</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.edit_info') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <!-- 歌曲百科只有网易云提供（对齐 Android neteaseExclusiveFeatureAvailable） -->
            <button v-if="commentTarget?.platform === 'netease'" class="np-more-list-item" @click="goToSubView('encyclopedia')" :title="t('player.encyclopedia_desc')">
              <span class="material-symbols-rounded">menu_book</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.encyclopedia') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <button class="np-more-list-item" @click="goToSubView('playback-stats')">
              <span class="material-symbols-rounded">bar_chart</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('stats.title') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <!-- 只有正在播放网易云音频的歌能收藏（对齐 Android canCollectToNeteasePlaylist） -->
            <button
              v-if="canCollectToNetease"
              class="np-more-list-item"
              :disabled="neteaseCollecting"
              :title="t('player.netease_playlist_collect_desc')"
              @click="openNeteasePlaylistPicker"
            >
              <span class="material-symbols-rounded">playlist_add</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.netease_playlist_collect') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <button
              v-if="canDislike(player.currentTrack)"
              class="np-more-list-item"
              :aria-pressed="isDisliked(player.currentTrack)"
              @click="toggleDislike(player.currentTrack)"
            >
              <span class="material-symbols-rounded" :class="{ filled: isDisliked(player.currentTrack) }">thumb_down</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ dislikeLabel(player.currentTrack) }}</span>
              </div>
            </button>
            <button
              v-if="artistChoices.length"
              class="np-more-list-item"
              :aria-busy="artistDislikeWaiting"
              @click="activateArtistDislike(openArtistPicker)"
            >
              <span class="material-symbols-rounded" :class="{ filled: markedArtists.length }">person_off</span>
              <div class="np-more-list-info">
                <Transition name="np-more-swap" mode="out-in">
                  <span :key="markedArtists.length ? 'marked' : 'action'" class="np-more-list-headline">
                    {{ t(markedArtists.length ? 'player.heartbeat_dislike_artist_marked' : 'player.heartbeat_dislike_artist_action') }}
                  </span>
                </Transition>
                <span class="np-more-list-desc">{{ artistDislikeNames }}</span>
              </div>
              <span v-if="artistChoices.length > 1" class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
          </div>

          <!-- 播放：音质、音频效果、下载 -->
          <div class="np-more-group">
            <button v-if="canSwitchCurrentAudioQuality" class="np-more-list-item" :disabled="player.isLoadingAudio" @click="openQualitySwitcher()">
              <span class="material-symbols-rounded">music_note</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.quality_switch') }}</span>
                <span class="np-more-list-desc">{{ currentAudioQualityLabel() || '—' }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <button class="np-more-list-item" :title="t('player.audio_effects_desc')" @click="goToSubView('effects')">
              <span class="material-symbols-rounded">tune</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.audio_effects') }}</span>
                <span v-if="audioEffectsSummary" class="np-more-list-desc">{{ audioEffectsSummary }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <button v-if="karaoke.supported" class="np-more-list-item" :class="{ active: karaoke.enabled }" :title="t('karaoke.desc')" @click="goToSubView('karaoke')">
              <span class="material-symbols-rounded">mic_external_on</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('karaoke.title') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
          </div>

          <!-- 歌词 -->
          <div class="np-more-group">
            <button v-if="player.currentTrack && biliSubtitleTarget(player.currentTrack)" class="np-more-list-item" @click="goToSubView('bili-subtitles')">
              <span class="material-symbols-rounded">subtitles</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('bili_subtitle.title') }}</span>
                <span v-if="currentLyrics.subtitle?.track" class="np-more-list-desc">{{ currentLyrics.subtitle.track.label }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <div class="np-more-list-item np-more-list-item--stepper">
              <button class="np-more-stepper-main" :title="lyricOffsetSummary" @click="goToSubView('offset')">
                <span class="material-symbols-rounded">timer</span>
                <div class="np-more-list-info">
                  <span class="np-more-list-headline">{{ t('player.lyric_offset') }}</span>
                  <span class="np-more-list-desc" :class="{ 'np-more-list-desc--custom': currentLyricUserOffsetMs !== 0 }">{{ formatLyricOffsetMs(currentLyricTotalOffsetMs) }}</span>
                </div>
              </button>
              <div class="np-more-stepper">
                <button :title="t('player.lyric_offset_later')" :aria-label="t('player.lyric_offset_later')" @click="nudgeLyricOffset(-1)">
                  <span class="material-symbols-rounded">remove</span>
                </button>
                <button :title="t('player.lyric_offset_earlier')" :aria-label="t('player.lyric_offset_earlier')" @click="nudgeLyricOffset(1)">
                  <span class="material-symbols-rounded">add</span>
                </button>
              </div>
            </div>
            <div class="np-more-list-item np-more-list-item--stepper">
              <button class="np-more-stepper-main" @click="goToSubView('fontsize')">
                <span class="material-symbols-rounded">format_size</span>
                <div class="np-more-list-info">
                  <span class="np-more-list-headline">{{ t('player.font_scale') }}</span>
                  <span class="np-more-list-desc">{{ Math.round(settings.lyricFontScale * 100) }}%</span>
                </div>
              </button>
              <div class="np-more-stepper">
                <button
                  :disabled="settings.lyricFontScale <= LYRIC_FONT_SCALE_MIN"
                  :title="t('player.font_scale_smaller')" :aria-label="t('player.font_scale_smaller')"
                  @click="nudgeLyricFontScale(-1)"
                >
                  <span class="material-symbols-rounded">text_decrease</span>
                </button>
                <button
                  :disabled="settings.lyricFontScale >= LYRIC_FONT_SCALE_MAX"
                  :title="t('player.font_scale_larger')" :aria-label="t('player.font_scale_larger')"
                  @click="nudgeLyricFontScale(1)"
                >
                  <span class="material-symbols-rounded">text_increase</span>
                </button>
              </div>
            </div>
            <WordAlignmentToggle />
            <button class="np-more-list-item" :class="{ active: desktopLyricsOpen }" @click="toggleDesktopLyrics">
              <span class="material-symbols-rounded">picture_in_picture_alt</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.desktop_lyrics') }}</span>
              </div>
              <span v-if="desktopLyricsOpen" class="material-symbols-rounded np-more-list-check">check</span>
            </button>
            <button v-if="desktopLyricsOpen" class="np-more-list-item" @click="toggleDesktopLyricsLock">
              <span class="material-symbols-rounded">{{ settings.desktopLyrics.locked ? 'lock' : 'lock_open' }}</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t(settings.desktopLyrics.locked ? 'desktop_lyrics.unlock' : 'desktop_lyrics.lock') }}</span>
              </div>
            </button>
            <button class="np-more-list-item" @click="openLyricsFill" :title="t('player.lyrics_fill_desc')">
              <span class="material-symbols-rounded">lyrics</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.lyrics_fill') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <button class="np-more-list-item" @click="openLyricsEditor()">
              <span class="material-symbols-rounded">edit_note</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.lyrics_editor') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
          </div>

          <!-- 浏览与分享 -->
          <div class="np-more-group">
            <button v-if="canManageBiliVideoSkip" class="np-more-list-item" @click="openBiliVideoSkip">
              <span class="material-symbols-rounded">skip_next</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.bili_skip_manage') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <button v-if="canViewAlbum" class="np-more-list-item" @click="openCurrentAlbum">
              <span class="material-symbols-rounded">library_music</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ albumLinkLabel }}</span>
              </div>
            </button>
            <button v-if="canViewNeteaseArtist" class="np-more-list-item" @click="openCurrentArtist">
              <span class="material-symbols-rounded">artist</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.view_artist', { name: primaryArtistName }) }}</span>
              </div>
            </button>
            <button v-if="auth.netease.loggedIn" class="np-more-list-item" :class="{ active: roaming.activeMode }" @click="goToSubView('roaming')">
              <span class="material-symbols-rounded">radio</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('roaming.title') }}</span>
                <span v-if="roaming.activeTitle" class="np-more-list-desc">{{ roaming.activeTitle }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
            <button class="np-more-list-item" @click="goToSubView('track-detail')" :title="t('player.track_detail_desc')">
              <span class="material-symbols-rounded">article</span>
              <div class="np-more-list-info">
                <span class="np-more-list-headline">{{ t('player.track_detail') }}</span>
              </div>
              <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
            </button>
          </div>
        </div>

        <template v-else-if="moreSheetView === 'bili-subtitles'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :aria-label="t('common.back')" @click="goBackToMain()"><span class="material-symbols-rounded">arrow_back</span></button>
            <h4 class="np-more-title">{{ t('bili_subtitle.title') }}</h4>
          </div>
          <BiliSubtitleSettings :track="player.currentTrack" />
        </template>

        <!-- 子视图：歌词偏移（显示与编辑的都是实际生效的偏移） -->
        <template v-else-if="moreSheetView === 'offset'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :title="t('common.back')" :aria-label="t('common.back')" @click="goBackToMain()">
              <span class="material-symbols-rounded">arrow_back</span>
            </button>
            <h4 class="np-more-title">{{ t('player.lyric_offset') }}</h4>
          </div>
          <div class="np-more-item">
            <div class="np-more-hint">
              {{ currentLyricSourceLabel
                ? t('player.lyric_offset_default_of', { source: currentLyricSourceLabel, value: formatLyricOffsetMs(currentLyricDefaultOffsetMs) })
                : t('player.lyric_offset_default', { value: formatLyricOffsetMs(currentLyricDefaultOffsetMs) }) }}
            </div>
            <div class="np-more-row">
              <button class="np-more-step-btn" :title="t('player.lyric_offset_later')" :aria-label="t('player.lyric_offset_later')" @click="nudgeLyricOffset(-1)">
                <span class="material-symbols-rounded">remove</span>
              </button>
              <input type="range"
                :min="lyricOffsetSliderMin" :max="lyricOffsetSliderMax" :step="LYRIC_OFFSET_STEP_MS"
                :value="currentLyricTotalOffsetMs"
                class="np-more-slider"
                :aria-label="t('player.lyric_offset')"
                @input="currentLyricTotalOffsetMs = parseInt(($event.target as HTMLInputElement).value)"
              />
              <button class="np-more-step-btn" :title="t('player.lyric_offset_earlier')" :aria-label="t('player.lyric_offset_earlier')" @click="nudgeLyricOffset(1)">
                <span class="material-symbols-rounded">add</span>
              </button>
              <EditableRangeValue
                v-model="currentLyricTotalOffsetMs"
                class="np-offset-value"
                :class="{ positive: currentLyricTotalOffsetMs > 0, negative: currentLyricTotalOffsetMs < 0 }"
                :min="lyricOffsetSliderMin"
                :max="lyricOffsetSliderMax"
                :step="LYRIC_OFFSET_STEP_MS"
                :display-value="formatLyricOffsetMs(currentLyricTotalOffsetMs)"
                input-suffix="ms"
                :aria-label="t('player.lyric_offset')"
              />
            </div>
            <p class="np-more-hint np-more-hint--below">{{ t('player.lyric_offset_hint') }}</p>
            <button v-if="currentLyricUserOffsetMs !== 0" class="np-more-text-btn" @click="resetLyricOffsetToDefault">
              <span class="material-symbols-rounded">restart_alt</span>
              {{ t('player.lyric_offset_reset', { value: formatLyricOffsetMs(currentLyricDefaultOffsetMs) }) }}
            </button>
          </div>
        </template>

        <!-- 子视图：字号 -->
        <template v-else-if="moreSheetView === 'fontsize'">
          <NowPlayingFontScaleView @back="goBackToMain()" />
        </template>

        <!-- 子视图：音频效果，与工具栏的音效弹层是同一个面板 -->
        <template v-else-if="moreSheetView === 'effects'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :title="t('common.back')" :aria-label="t('common.back')" @click="goBackToMain()">
              <span class="material-symbols-rounded">arrow_back</span>
            </button>
            <h4 class="np-more-title">{{ t('player.audio_effects') }}</h4>
          </div>
          <AudioEffectsPanel class="np-more-effects" @details="openAudioEffectsSettings" />
        </template>

        <template v-else-if="moreSheetView === 'karaoke'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :aria-label="t('common.back')" @click="goBackToMain()">
              <span class="material-symbols-rounded">arrow_back</span>
            </button>
            <h4 class="np-more-title">{{ t('karaoke.title') }}</h4>
          </div>
          <KaraokePanel class="np-more-effects" />
        </template>

        <!-- 子视图：获取歌曲信息 -->
        <template v-else-if="moreSheetView === 'search'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :title="t('common.back')" :aria-label="t('common.back')" @click="goBackToMain()">
              <span class="material-symbols-rounded">arrow_back</span>
            </button>
            <h4 class="np-more-title">{{ t('player.get_info') }}</h4>
          </div>
          <div class="np-more-search-bar">
            <input
              v-model="searchQuery"
              class="np-more-input"
              :placeholder="t('player.search_song')"
              @keydown.enter="isImeKey($event) || doSearch()"
            />
            <button class="np-more-search-btn" :title="t('nav.search')" :aria-label="t('nav.search')" @click="doSearch" :disabled="isSearching">
              <span class="material-symbols-rounded">search</span>
            </button>
          </div>
          <div class="np-more-segmented platform">
            <button
              :class="{ active: infoSearchPlatform === 'netease' }"
              @click="selectInfoSearchPlatform('netease')"
            >
              {{ t('player.source_netease') }}
            </button>
            <button
              :class="{ active: infoSearchPlatform === 'qq' }"
              @click="selectInfoSearchPlatform('qq')"
            >
              {{ t('player.source_qq') }}
            </button>
            <button
              :class="{ active: infoSearchPlatform === 'bilibili' }"
              @click="selectInfoSearchPlatform('bilibili')"
            >
              Bilibili
            </button>
            <button
              :class="{ active: infoSearchPlatform === 'youtube' }"
              @click="selectInfoSearchPlatform('youtube')"
            >
              YouTube
            </button>
          </div>
          <div v-if="isSearching" class="np-more-status">{{ t('player.searching') }}</div>
          <div v-else-if="infoSearchFailed" class="np-more-status">{{ t('explore.search_failed') }}</div>
          <div v-else-if="infoSearched && searchResults.length === 0" class="np-more-status">{{ t('player.no_results') }}</div>
          <div class="np-more-search-results" :class="{ compact: !!infoApplyCandidate }">
            <button
              v-for="(r, ri) in searchResults"
              :key="ri"
              class="np-more-search-item"
              :class="{ active: infoApplyCandidate === r }"
              @click="applySearchResult(r)"
            >
              <BilibiliCoverImage :src="r.cover_url" class="np-more-search-cover"><span class="np-more-search-cover np-more-search-cover-fallback material-symbols-rounded filled">music_note</span></BilibiliCoverImage>
              <div class="np-more-search-info">
                <span class="np-more-search-title">{{ r.title }}</span>
                <span class="np-more-search-artist">{{ r.artist }}</span>
              </div>
              <span class="np-more-search-source">{{ platformLabel(r.source, t) }}</span>
            </button>
          </div>
          <div v-if="infoApplyCandidate" ref="fieldPickerRef" class="np-more-field-picker">
            <div class="np-more-candidate-preview">
              <BilibiliCoverImage
                v-if="infoApplyCandidate.cover_url || infoApplyCandidate.coverUrl"
                :src="infoApplyCandidate.cover_url || infoApplyCandidate.coverUrl"
                class="np-more-candidate-cover"
              />
              <div class="np-more-search-info">
                <span class="np-more-search-title">{{ infoApplyCandidate.title }}</span>
                <span class="np-more-search-artist">{{ infoApplyCandidate.artist }}</span>
              </div>
            </div>
            <div class="np-more-field-title">{{ t('player.fill_fields_title') }}</div>
            <div class="np-more-field-options">
              <label class="np-more-chip">
                <input v-model="applyInfoFields.title" type="checkbox" />
                <span>{{ t('player.song_title') }}</span>
              </label>
              <label class="np-more-chip">
                <input v-model="applyInfoFields.artist" type="checkbox" />
                <span>{{ t('player.artist_name') }}</span>
              </label>
              <label class="np-more-chip">
                <input v-model="applyInfoFields.cover" type="checkbox" />
                <span>{{ t('player.fill_field_cover') }}</span>
              </label>
              <label class="np-more-chip">
                <input v-model="applyInfoFields.lyrics" type="checkbox" />
                <span>{{ t('player.fill_field_lyrics') }}</span>
              </label>
            </div>
            <div class="np-more-form-actions compact">
              <button class="np-more-form-btn primary" :disabled="isApplyingInfo" @click="confirmApplySearchResult">
                <span class="material-symbols-rounded">check</span>
                {{ t('player.apply_selection') }}
              </button>
              <button class="np-more-form-btn" @click="infoApplyCandidate = null">
                {{ t('common.cancel') }}
              </button>
            </div>
          </div>
        </template>

        <!-- 子视图：编辑歌曲信息 -->
        <template v-else-if="moreSheetView === 'editinfo'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :title="t('common.back')" :aria-label="t('common.back')" @click="goBackToMain()">
              <span class="material-symbols-rounded">arrow_back</span>
            </button>
            <h4 class="np-more-title">{{ t('player.edit_info') }}</h4>
          </div>
          <div class="np-more-form">
            <label class="np-more-form-label">{{ t('player.song_title') }}</label>
            <input v-model="editTitle" class="np-more-input" />

            <label class="np-more-form-label">{{ t('player.artist_name') }}</label>
            <input v-model="editArtist" class="np-more-input" />

            <label class="np-more-form-label">{{ t('player.cover_url_label') }}</label>
            <input v-model="editCoverUrl" class="np-more-input" />

            <!-- 对齐 Android：歌曲信息里直接进歌词编辑 -->
            <div class="np-more-form-actions">
              <button class="np-more-form-btn" @click="openLyricsEditor('editinfo')">
                <span class="material-symbols-rounded">edit_note</span>
                {{ t('player.edit_lyrics') }}
              </button>
            </div>

            <div class="np-more-form-actions">
              <button class="np-more-form-btn primary" @click="saveEditInfo">
                <span class="material-symbols-rounded">check</span>
                {{ t('common.save') }}
              </button>
              <button v-if="player.hasOriginalTrackInfo()" class="np-more-form-btn" @click="restoreInfo">
                <span class="material-symbols-rounded">restore</span>
                {{ t('player.restore_original') }}
              </button>
            </div>
          </div>
        </template>

        <!-- 子视图：歌曲详情 -->
        <template v-else-if="moreSheetView === 'track-detail'">
          <NowPlayingTrackDetail />
        </template>

        <!-- 子视图：歌曲百科 -->
        <template v-else-if="moreSheetView === 'encyclopedia'">
          <NowPlayingEncyclopedia />
        </template>

        <!-- 子视图：私人漫游，与首页卡片的「全部场景」是同一个面板 -->
        <template v-else-if="moreSheetView === 'roaming'">
          <NowPlayingRoaming />
        </template>

        <!-- 子视图：这首歌的播放统计 -->
        <template v-else-if="moreSheetView === 'playback-stats'">
          <NowPlayingPlaybackStats />
        </template>

        <template v-else-if="moreSheetView === 'netease-playlist'">
          <NowPlayingNeteasePlaylist :locked-id="neteaseCollectTargetId" />
        </template>

        <!-- 子视图：歌里有多位歌手时选不喜欢哪一位 -->
        <template v-else-if="moreSheetView === 'dislike-artists'">
          <NowPlayingDislikeArtists
            :choices="artistChoices"
            :is-marked="isArtistMarked"
            @toggle="toggleArtistDislike"
            @back="goBackToMain()"
          />
        </template>

        <!-- 子视图：音质切换 -->
        <template v-else-if="moreSheetView === 'quality'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :title="t('common.back')" :aria-label="t('common.back')" @click="goBackToMain()">
              <span class="material-symbols-rounded">arrow_back</span>
            </button>
            <h4 class="np-more-title">{{ t('player.quality_switch') }}</h4>
          </div>
          <div v-if="canSwitchCurrentAudioQuality" class="np-more-quality-list">
            <button
              v-for="q in switchableQualities"
              :key="q.key"
              class="np-more-quality-item"
              :class="{ active: currentQualityKey() === q.key }"
              :disabled="isQualitySwitching"
              @click="switchQuality(q.key)"
            >
              <span>{{ t(q.label) }}</span>
              <span
                v-if="currentQualityKey() === q.key"
                class="material-symbols-rounded"
                style="font-size: 18px"
              >check</span>
            </button>
            <div v-if="isQualitySwitching" class="np-more-status">{{ t('player.quality_changing') }}</div>
          </div>
          <div v-else class="np-more-status">{{ t('player.not_available') }}</div>
        </template>

        <!-- 子视图：歌词编辑器（对齐 Android LyricsEditorSheet） -->
        <template v-else-if="moreSheetView === 'lyrics-editor'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :title="t('common.back')" :aria-label="t('common.back')" @click="leaveLyricsEditor()">
              <span class="material-symbols-rounded">arrow_back</span>
            </button>
            <h4 class="np-more-title">{{ t('player.lyrics_editor') }}</h4>
            <button class="np-more-header-action" @click="openLyricMatch('editor')">
              <span class="material-symbols-rounded">manage_search</span>
              {{ t('player.lyrics_match_action') }}
            </button>
          </div>
          <div class="np-lyrics-editor">
            <div class="np-more-segmented">
              <button
                :class="{ active: lyricsEditorTab === 'original' }"
                @click="lyricsEditorTab = 'original'"
              >
                {{ t('player.lyrics_editor_original') }}
              </button>
              <button
                :class="{ active: lyricsEditorTab === 'translation' }"
                @click="lyricsEditorTab = 'translation'"
              >
                {{ t('player.lyrics_editor_translation') }}
              </button>
              <button
                :class="{ active: lyricsEditorTab === 'romanization' }"
                @click="lyricsEditorTab = 'romanization'"
              >
                {{ t('player.lyrics_editor_romanization') }}
              </button>
            </div>
            <textarea
              v-if="lyricsEditorTab === 'original'"
              v-model="lyricsEditorText"
              class="np-lyrics-textarea"
              :placeholder="t('player.lyrics_editor_placeholder')"
              spellcheck="false"
            />
            <textarea
              v-else-if="lyricsEditorTab === 'translation'"
              v-model="lyricsTranslationEditorText"
              class="np-lyrics-textarea"
              :placeholder="t('player.lyrics_translation_placeholder')"
              spellcheck="false"
            />
            <textarea
              v-else
              v-model="lyricsRomanizationEditorText"
              class="np-lyrics-textarea"
              :placeholder="t('player.lyrics_romanization_placeholder')"
              spellcheck="false"
            />
            <div class="np-more-form-actions">
              <button class="np-more-form-btn primary" @click="applyLyricsFromEditor">
                <span class="material-symbols-rounded">check</span>
                {{ t('player.lyrics_apply') }}
              </button>
              <button class="np-more-form-btn" @click="clearLyricsFromEditor">
                <span class="material-symbols-rounded">clear_all</span>
                {{ t('player.lyrics_clear') }}
              </button>
            </div>
          </div>
        </template>

        <!-- 子视图：歌词匹配（对齐 Android 歌词编辑器「匹配」；从菜单进来时直接应用） -->
        <template v-else-if="moreSheetView === 'lyrics-fill'">
          <div class="np-more-sub-header">
            <button class="np-more-back" :title="t('common.back')" :aria-label="t('common.back')" @click="leaveLyricMatch()">
              <span class="material-symbols-rounded">arrow_back</span>
            </button>
            <h4 class="np-more-title">{{ t(lyricMatchTarget === 'editor' ? 'player.lyrics_match' : 'player.lyrics_fill') }}</h4>
          </div>
          <LyricsMatchPanel
            v-if="player.currentTrack"
            :key="`${lyricMatchSession}:${player.currentTrack.id}`"
            :title="player.currentTrack.title"
            :artist="player.currentTrack.artist"
            :album="player.currentTrack.album"
            :duration-ms="player.currentTrack.durationMs || 0"
            :playback-source="currentSource"
            :prefer-word-timed="settings.preferWordTimedLyrics"
            :apply-label="t(lyricMatchTarget === 'editor' ? 'player.lyrics_match_fill_editor' : 'player.lyrics_match_apply')"
            @pick="onLyricMatchPicked"
          />
        </template>

        </div>
        </Transition>

      </div>
    </div>
    </Transition>
  </Teleport>
</template>
