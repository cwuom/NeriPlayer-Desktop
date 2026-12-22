<script setup lang="ts">
// 首页的每日推荐卡片（对齐 Android HomeDailyRecommendCard）：底图是第一首歌的封面模糊后压暗，
// 点卡片进完整列表，「播放全部」直接开播
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import type { HomeSectionState } from '@/modules/library/neteaseHome'
import { homeSectionFailureText } from '@/modules/search/neteaseFailure'

const props = defineProps<{ section: HomeSectionState }>()
const emit = defineEmits<{ open: []; play: []; retry: [] }>()
const { t, locale } = useI18n()

const DATE_REFRESH_MS = 60_000
const covers = computed(() => [...new Set(props.section.songs.map(song => song.coverUrl).filter(Boolean))].slice(0, 3))
const hasSongs = computed(() => props.section.songs.length > 0)
const errorText = computed(() => {
  const failure = homeSectionFailureText(props.section.error)
  return t(failure.key, failure.params ?? {})
})
// 刷新失败时旧的日推还在，照样能播，但要说明没刷新成功
const refreshFailed = computed(() => !!props.section.error && !props.section.loading)
const subtitle = computed(() => {
  if (refreshFailed.value) return errorText.value
  if (hasSongs.value) return t('home.daily_card_subtitle', { count: props.section.songs.length })
  return props.section.loading ? t('player.loading') : t('home.no_recommendations')
})

// 应用常驻不关，日期要跟着跨天走
const now = ref(new Date())
const month = computed(() => new Intl.DateTimeFormat(locale.value, { month: 'short' }).format(now.value))
const day = computed(() => now.value.getDate())
let timer: number | undefined
onMounted(() => { timer = window.setInterval(() => { now.value = new Date() }, DATE_REFRESH_MS) })
onBeforeUnmount(() => window.clearInterval(timer))
</script>

<template>
  <section class="daily-card" :aria-label="t('home.daily_recommend')">
    <Transition name="daily-fade">
      <span v-if="covers[0]" :key="covers[0]" class="daily-backdrop" aria-hidden="true">
        <BilibiliCoverImage :src="covers[0]" />
      </span>
    </Transition>
    <button type="button" class="daily-hit" :aria-label="t('home.daily_recommend')" @click="emit('open')" />
    <div class="daily-body">
      <div class="daily-head">
        <span class="daily-leaf" aria-hidden="true">
          <span class="daily-month">{{ month }}</span>
          <span class="daily-day">{{ day }}</span>
        </span>
        <div class="daily-text">
          <h2 class="daily-title">{{ t('home.daily_recommend') }}</h2>
          <p class="daily-subtitle" :title="subtitle">{{ subtitle }}</p>
        </div>
      </div>
      <div class="daily-actions">
        <button v-if="hasSongs" type="button" class="daily-pill" @click="emit('play')">
          <span class="material-symbols-rounded filled" aria-hidden="true">play_arrow</span>{{ t('player.play_all') }}
        </button>
        <button v-if="refreshFailed" type="button" class="daily-pill" :class="{ tonal: hasSongs }" @click="emit('retry')">
          <span class="material-symbols-rounded" aria-hidden="true">refresh</span>{{ t('player.retry') }}
        </button>
      </div>
    </div>
    <div v-if="covers.length" class="daily-deck" :style="{ '--deck-count': covers.length }" aria-hidden="true">
      <span v-for="(cover, index) in covers" :key="cover" class="daily-deck-cover" :style="{ '--deck-index': index }">
        <BilibiliCoverImage :src="cover" />
      </span>
    </div>
  </section>
</template>

<style scoped lang="scss">
/* 封面底图明暗不定，文字固定用白色压在深色渐变上，不跟随主题 */
.daily-card {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  min-width: 0;
  min-height: 148px;
  padding: 18px;
  overflow: hidden;
  border-radius: var(--radius-lg);
  background: #26262b;
  color: #fff;
  box-shadow: var(--shadow-1);
  container: daily-card / inline-size;
}

.daily-backdrop {
  position: absolute;
  inset: 0;

  :deep(img) {
    width: 100%;
    height: 100%;
    object-fit: cover;
    filter: blur(28px) saturate(1.6);
    transform: scale(1.3);
  }

  &::after {
    content: '';
    position: absolute;
    inset: 0;
    background: linear-gradient(90deg, rgb(0 0 0 / 0.54), rgb(0 0 0 / 0.2));
  }
}

.daily-hit {
  position: absolute;
  inset: 0;
  border-radius: inherit;
  transition: background var(--duration-short);

  &:hover { background: rgb(255 255 255 / 0.06); }
  &:focus-visible { outline: 2px solid #fff; outline-offset: -4px; }
}

.daily-body {
  position: relative;
  display: flex;
  flex: 1;
  flex-direction: column;
  align-self: stretch;
  justify-content: space-between;
  gap: 14px;
  min-width: 0;
  pointer-events: none;
}

.daily-head { display: flex; align-items: center; gap: 12px; min-width: 0; }

.daily-leaf {
  display: flex;
  flex: 0 0 auto;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  min-width: 44px;
  height: 48px;
  padding: 0 6px;
  border-radius: 12px;
  background: rgb(255 255 255 / 0.18);
  box-shadow: inset 0 0 0 1px rgb(255 255 255 / 0.16);
}

.daily-month { font-size: var(--fs-10); font-weight: 600; line-height: 1.2; white-space: nowrap; opacity: 0.86; }
.daily-day { font-size: calc(20px * var(--text-scale)); font-weight: 750; line-height: 1.1; font-variant-numeric: tabular-nums; }
.daily-text { min-width: 0; }
.daily-title { font-size: calc(17px * var(--text-scale)); font-weight: 700; letter-spacing: var(--tracking-title); line-height: 1.35; }

.daily-subtitle {
  display: -webkit-box;
  overflow: hidden;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  font-size: var(--fs-12);
  line-height: 1.5;
  opacity: 0.82;
}

.daily-actions { display: flex; flex-wrap: wrap; gap: 8px; min-height: 34px; }

.daily-pill {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 34px;
  padding: 0 16px 0 10px;
  border-radius: var(--radius-full);
  background: #fff;
  color: #1c1b20;
  font-size: var(--fs-13);
  font-weight: 650;
  white-space: nowrap;
  pointer-events: auto;
  transition: background var(--duration-short), transform var(--duration-short);

  .material-symbols-rounded { font-size: 20px; }
  &:hover { background: rgb(255 255 255 / 0.9); }
  &:active { transform: scale(0.97); }
  &:focus-visible { outline: 2px solid #fff; outline-offset: 2px; }

  &.tonal {
    background: rgb(255 255 255 / 0.18);
    color: #fff;

    &:hover { background: rgb(255 255 255 / 0.28); }
  }
}

.daily-deck {
  --deck-size: 104px;
  --deck-peek: 20px;
  position: relative;
  flex: 0 0 auto;
  width: calc(var(--deck-size) + var(--deck-peek) * (var(--deck-count) - 1));
  height: var(--deck-size);
  pointer-events: none;
}

.daily-deck-cover {
  --size: calc(var(--deck-size) * (1 - 0.14 * var(--deck-index)));
  position: absolute;
  top: calc((var(--deck-size) - var(--size)) / 2);
  left: calc(var(--deck-size) + var(--deck-peek) * var(--deck-index) - var(--size));
  z-index: calc(3 - var(--deck-index));
  width: var(--size);
  height: var(--size);
  overflow: hidden;
  border-radius: calc(var(--size) * 0.16);
  background: #3a3a40;

  :deep(img) { width: 100%; height: 100%; object-fit: cover; }

  &::after {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: inherit;
    background: rgb(0 0 0 / calc(0.22 * var(--deck-index)));
    box-shadow: inset 0 0 0 1px rgb(255 255 255 / 0.16);
  }
}

@container daily-card (max-width: 420px) {
  .daily-deck { --deck-size: 84px; --deck-peek: 14px; }
}

.daily-fade-enter-active, .daily-fade-leave-active { transition: opacity 320ms ease; }
.daily-fade-enter-from, .daily-fade-leave-to { opacity: 0; }
</style>
