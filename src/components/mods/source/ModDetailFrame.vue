<script setup lang="ts">
// 模组音源的歌单、专辑和歌手页共用的外框：返回、页内搜索、封面和名字，还有回到正在放的歌
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import LocateTrackFab from '@/components/LocateTrackFab.vue'
import ModBarButtons from '@/components/mods/places/ModBarButtons.vue'
import ModPlaceCards from '@/components/mods/places/ModPlaceCards.vue'
import { useLocateCurrentTrack } from '@/composables/useLocateCurrentTrack'

const props = defineProps<{
  title: string
  coverUrl: string
  icon: string
  round?: boolean
  searchable?: boolean
  /** 模组的按钮和卡片放在哪一类页面上，看到的是哪一个 */
  place: 'playlist' | 'album' | 'artist'
  subject: object
  /** 正在放的歌在这个列表里的编号 */
  currentKey?: string | null
  selecting?: boolean
  ensureRendered?: (key: string) => boolean
}>()
const search = defineModel<string>('search', { default: '' })
const { t } = useI18n()
const router = useRouter()

const root = ref<HTMLElement | null>(null)
const { fabVisible, locate } = useLocateCurrentTrack({
  containerRef: root,
  currentKey: computed(() => props.currentKey ?? null),
  suppressed: computed(() => props.selecting ?? false),
  ensureRendered: key => props.ensureRendered?.(key) ?? false,
})
</script>

<template>
  <div ref="root" class="detail-view">
    <header class="detail-header" data-tauri-drag-region>
      <button type="button" class="back-btn" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
      <div v-if="searchable" class="header-search">
        <span class="material-symbols-rounded search-icon">search</span>
        <input v-model="search" class="search-input" :placeholder="t('player.search_tracks')" :aria-label="t('player.search_tracks')" />
      </div>
      <ModBarButtons :place="`${place}.top`" :subject="subject" />
    </header>

    <section class="detail-hero">
      <div class="hero-cover" :class="{ round }">
        <BilibiliCoverImage v-if="coverUrl" :src="coverUrl">
          <span class="material-symbols-rounded filled mod-hero-icon">{{ icon }}</span>
        </BilibiliCoverImage>
        <span v-else class="material-symbols-rounded filled mod-hero-icon">{{ icon }}</span>
      </div>
      <div class="hero-info">
        <h1 class="hero-title">{{ title }}</h1>
        <slot name="about" />
        <div class="hero-actions"><slot name="actions" /></div>
      </div>
    </section>

    <ModPlaceCards class="mod-detail-cards" :place="`${place}.top`" :subject="subject" />
    <slot />
    <LocateTrackFab :visible="fabVisible" :label="t('player.locate_current')" @click="locate" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.detail-view { --server-selection-top: calc(var(--titlebar-height, 48px) + 4px); }
.hero-cover.round { border-radius: 50%; }
.mod-hero-icon { font-size: 48px; opacity: 0.3; }
.mod-detail-cards { margin-top: 20px; }
</style>
