<script setup lang="ts">
import { computed, watch } from 'vue'
import { storeToRefs } from 'pinia'
import { useI18n } from 'vue-i18n'
import { useSettingsStore } from '@/stores/settings'
import { useRecommendStore } from '@/stores/recommend'
import CustomSelect from '@/components/ui/CustomSelect.vue'
import {
  derivedYouTubeLocale,
  YOUTUBE_CONTENT_COUNTRIES,
  YOUTUBE_CONTENT_LANGUAGES,
  youtubeCatalogKey,
} from '@/modules/youtube/youtubeContent'

// YouTube 内容语言、地区与露骨 / MV 过滤（对齐 Android YouTubeContentSettingsSection）
const { t, locale: uiLocale } = useI18n()
const settings = useSettingsStore()
const recommend = useRecommendStore()
const {
  locale, youtubeContentLanguage, youtubeContentCountry, youtubeHideExplicit, youtubeHideMusicVideos,
} = storeToRefs(settings)

function displayName(code: string, type: 'language' | 'region'): string {
  try {
    return new Intl.DisplayNames([uiLocale.value], { type }).of(code) ?? code
  } catch {
    return code
  }
}

function localizedChoices(codes: readonly string[], type: 'language' | 'region') {
  const collator = new Intl.Collator(uiLocale.value)
  return codes
    .map(code => ({ value: code, label: displayName(code, type) }))
    .sort((a, b) => collator.compare(a.label, b.label))
}

const derived = computed(() => derivedYouTubeLocale(locale.value))
const languageOptions = computed(() => [
  { value: '', label: t('settings.youtube_content_automatic', { value: displayName(derived.value.hl, 'language') }) },
  ...localizedChoices(YOUTUBE_CONTENT_LANGUAGES, 'language'),
])
const countryOptions = computed(() => [
  { value: '', label: t('settings.youtube_content_automatic', { value: displayName(derived.value.gl, 'region') }) },
  ...localizedChoices(YOUTUBE_CONTENT_COUNTRIES, 'region'),
])

// 换了语言、地区或过滤开关就按新目录重拉首页和资料库（对齐 Android catalogKeyFlow）；
// 以后端实际保存成功的值为准：保存失败不重拉旧目录，之后防抖重试成功仍会触发
watch(() => settings.savedSnapshot && youtubeCatalogKey(settings.savedSnapshot, true), (key, previous) => {
  if (key && previous && key !== previous) recommend.reloadYouTubeCatalog()
})
</script>

<template>
  <div class="youtube-content-settings">
    <div class="section-label">{{ t('settings.group_youtube_content') }}</div>
    <div class="setting-card setting-card--select">
      <div class="setting-icon-wrap"><span class="material-symbols-rounded">translate</span></div>
      <div class="setting-info">
        <div class="setting-title">{{ t('settings.youtube_content_language') }}</div>
      </div>
      <CustomSelect v-model="youtubeContentLanguage" class="settings-select" :options="languageOptions"
        :label="t('settings.youtube_content_language')" />
    </div>
    <div class="setting-card setting-card--select">
      <div class="setting-icon-wrap"><span class="material-symbols-rounded">public</span></div>
      <div class="setting-info">
        <div class="setting-title">{{ t('settings.youtube_content_country') }}</div>
      </div>
      <CustomSelect v-model="youtubeContentCountry" class="settings-select" :options="countryOptions"
        :label="t('settings.youtube_content_country')" />
    </div>
    <div class="setting-card">
      <div class="setting-icon-wrap"><span class="material-symbols-rounded">explicit</span></div>
      <div class="setting-info">
        <div class="setting-title">{{ t('settings.youtube_content_hide_explicit') }}</div>
      </div>
      <label class="m3-switch">
        <input v-model="youtubeHideExplicit" type="checkbox" :aria-label="t('settings.youtube_content_hide_explicit')" />
        <span class="track"><span class="thumb"><span v-if="youtubeHideExplicit" class="material-symbols-rounded" style="font-size: 14px">check</span></span></span>
      </label>
    </div>
    <div class="setting-card">
      <div class="setting-icon-wrap"><span class="material-symbols-rounded">videocam_off</span></div>
      <div class="setting-info">
        <div class="setting-title">{{ t('settings.youtube_content_hide_videos') }}</div>
      </div>
      <label class="m3-switch">
        <input v-model="youtubeHideMusicVideos" type="checkbox" :aria-label="t('settings.youtube_content_hide_videos')" />
        <span class="track"><span class="thumb"><span v-if="youtubeHideMusicVideos" class="material-symbols-rounded" style="font-size: 14px">check</span></span></span>
      </label>
    </div>
  </div>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.card;
@include primitives.card-body;
@include primitives.card-text;
@include primitives.select-card;

.youtube-content-settings > .section-label:first-child {
  margin-top: 28px;
}
</style>
