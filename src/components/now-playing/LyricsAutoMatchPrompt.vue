<script setup lang="ts">
// 按书名号里的歌名自动匹配到歌词后，在歌词区左下角常驻询问是否对应（#53）；不点按钮不会消失
import { computed, reactive } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { autoLyricMatchTitle, confirmAutoLyricMatch, isAutoLyricMatchConfirmed } from '@/modules/lyrics/autoLyricConfirm'
import { getPlaybackSourceKind } from '@/modules/playback/playbackSource'

const emit = defineEmits<{ rematch: [] }>()

const { t } = useI18n()
const player = usePlayerStore()
const currentLyrics = useCurrentLyricsStore()
// 本次运行里已确认或关掉的曲目；确认的另外持久化，关掉的下次启动还会再问
const handled = reactive(new Set<string>())

const matchedTitle = computed(() => {
  const track = player.currentTrack
  if (!track || !currentLyrics.autoMatched || currentLyrics.loading || !currentLyrics.lines.length) return null
  if (handled.has(track.id) || isAutoLyricMatchConfirmed(track.id)) return null
  return autoLyricMatchTitle(track, getPlaybackSourceKind(track))
})

function confirm() {
  const track = player.currentTrack
  if (!track) return
  confirmAutoLyricMatch(track.id)
  handled.add(track.id)
}

function dismiss() {
  const track = player.currentTrack
  if (track) handled.add(track.id)
}
</script>

<template>
  <Transition name="np-auto-lyric">
    <aside
      v-if="matchedTitle"
      class="np-auto-lyric"
      role="group"
      :aria-label="t('player.lyrics_auto_match_label')"
    >
      <span class="material-symbols-rounded np-auto-lyric-icon" aria-hidden="true">manage_search</span>
      <p class="np-auto-lyric-text" aria-live="polite">{{ t('player.lyrics_auto_match_prompt', { title: matchedTitle }) }}</p>
      <div class="np-auto-lyric-actions">
        <button type="button" class="np-auto-lyric-btn primary" @click="confirm">{{ t('player.lyrics_auto_match_confirm') }}</button>
        <button type="button" class="np-auto-lyric-btn" @click="emit('rematch')">{{ t('player.lyrics_auto_match_rematch') }}</button>
      </div>
      <button
        type="button"
        class="np-auto-lyric-close"
        :title="t('player.lyrics_auto_match_dismiss')"
        :aria-label="t('player.lyrics_auto_match_dismiss')"
        @click="dismiss"
      >
        <span class="material-symbols-rounded" aria-hidden="true">close</span>
      </button>
    </aside>
  </Transition>
</template>

<style scoped lang="scss">
.np-auto-lyric {
  position: absolute;
  left: 8px;
  bottom: 16px;
  z-index: 2;
  display: grid;
  grid-template-columns: auto 1fr auto;
  grid-template-areas:
    'icon text close'
    'icon actions close';
  column-gap: 10px;
  row-gap: 8px;
  align-items: start;
  max-width: min(360px, calc(100% - 16px));
  padding: 12px 8px 12px 14px;
  border: 1px solid rgba(255, 255, 255, 0.12);
  border-radius: 16px;
  background: rgba(20, 20, 24, 0.62);
  backdrop-filter: blur(18px) saturate(1.2);
  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.28);
  color: rgba(255, 255, 255, 0.88);
}

.np-auto-lyric-icon {
  grid-area: icon;
  font-size: 20px;
  color: rgba(255, 255, 255, 0.6);
}

.np-auto-lyric-text {
  grid-area: text;
  margin: 0;
  font-size: var(--fs-13);
  line-height: 1.45;
  overflow-wrap: anywhere;
}

.np-auto-lyric-actions {
  grid-area: actions;
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.np-auto-lyric-btn {
  padding: 6px 14px;
  border: 1px solid rgba(255, 255, 255, 0.2);
  border-radius: 999px;
  background: transparent;
  color: rgba(255, 255, 255, 0.88);
  font-size: var(--fs-12-5);
  font-weight: 500;
  cursor: pointer;
  transition: background 0.15s, border-color 0.15s;

  &:hover { background: rgba(255, 255, 255, 0.1); }

  &.primary {
    border-color: transparent;
    background: rgba(255, 255, 255, 0.9);
    color: #1b1b1f;

    &:hover { background: white; }
  }

  &:focus-visible { outline: 2px solid rgba(255, 255, 255, 0.85); outline-offset: 2px; }
}

.np-auto-lyric-close {
  grid-area: close;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  border: none;
  border-radius: 50%;
  background: transparent;
  color: rgba(255, 255, 255, 0.55);
  cursor: pointer;

  .material-symbols-rounded { font-size: 18px; }
  &:hover { background: rgba(255, 255, 255, 0.1); color: rgba(255, 255, 255, 0.9); }
  &:focus-visible { outline: 2px solid rgba(255, 255, 255, 0.85); outline-offset: 1px; }
}

.np-auto-lyric-enter-active,
.np-auto-lyric-leave-active {
  transition: opacity 220ms ease, transform 280ms cubic-bezier(0.22, 1, 0.36, 1);
}

.np-auto-lyric-enter-from,
.np-auto-lyric-leave-to {
  opacity: 0;
  transform: translateY(8px);
}

@media (prefers-reduced-motion: reduce) {
  .np-auto-lyric-enter-active,
  .np-auto-lyric-leave-active { transition: opacity 120ms linear; }
  .np-auto-lyric-enter-from,
  .np-auto-lyric-leave-to { transform: none; }
}
</style>
