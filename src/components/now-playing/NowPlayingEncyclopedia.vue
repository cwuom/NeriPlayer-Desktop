<script setup lang="ts">
// 更多面板的歌曲百科子视图（对齐 Android SongEncyclopediaContent）：只在网易云歌曲上提供
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import { usePlayerStore } from '@/stores/player'
import {
  buildEncyclopediaSections,
  encyclopediaArtistCounts,
  fetchNeteaseSongEncyclopedia,
  type EncyclopediaArtist,
  type SongEncyclopedia,
} from '@/modules/netease/songEncyclopedia'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import { toHttpsImageUrl } from '@/utils/trackCover'
import ExpandableText from '../ui/ExpandableText.vue'
import { useNowPlayingSheetContext } from './sheetContext'

type EncyclopediaStatus = 'loading' | 'ready' | 'empty' | 'failed' | 'unsupported'

const log = createLogger('now-playing')
const player = usePlayerStore()
const router = useRouter()
const { t } = useI18n()
const { goBackToMain, hideMoreSheet, emit, commentTarget } = useNowPlayingSheetContext()

const songId = computed(() => (commentTarget.value?.platform === 'netease' ? commentTarget.value.target : null))
const status = ref<EncyclopediaStatus>('loading')
const data = ref<SongEncyclopedia | null>(null)
// 快速切歌时旧请求晚回来，按序号丢弃，不把上一首的百科显示到新歌上
let requestToken = 0

async function load() {
  const id = songId.value
  const token = ++requestToken
  data.value = null
  if (!id) {
    status.value = 'unsupported'
    return
  }
  status.value = 'loading'
  try {
    const result = await fetchNeteaseSongEncyclopedia(id)
    if (token !== requestToken) return
    data.value = result
    status.value = result ? 'ready' : 'empty'
  } catch (error) {
    if (token !== requestToken) return
    log.warn('encyclopedia load failed:', summarizeLogError(error))
    status.value = 'failed'
  }
}

watch(songId, () => { void load() }, { immediate: true })
onBeforeUnmount(() => { requestToken += 1 })

const sections = computed(() => {
  const track = player.currentTrack
  if (!data.value || !track) return []
  return buildEncyclopediaSections(data.value, track)
})

function artistCountsText(artist: EncyclopediaArtist) {
  const counts = encyclopediaArtistCounts(artist)
  return counts ? t('player.encyclopedia_artist_counts', counts) : ''
}

function openArtist(artist: EncyclopediaArtist) {
  hideMoreSheet()
  // 先收起正在播放页，再跳转歌手页，避免详情盖在播放页下面
  emit('collapse')
  void router.push({ name: 'netease-artist', params: { id: String(artist.artistId) }, query: { name: artist.name } })
}
</script>

<template>
  <div class="np-more-sub-header">
    <button class="np-more-back" :aria-label="t('common.back')" @click="goBackToMain()">
      <span class="material-symbols-rounded">arrow_back</span>
    </button>
    <h4 class="np-more-title">{{ t('player.encyclopedia') }}</h4>
  </div>

  <div v-if="status === 'loading'" class="np-more-status" role="status">{{ t('player.encyclopedia_loading') }}</div>
  <div v-else-if="status === 'empty'" class="np-more-status">{{ t('player.encyclopedia_empty') }}</div>
  <div v-else-if="status === 'unsupported'" class="np-more-status">{{ t('player.encyclopedia_not_supported') }}</div>
  <div v-else-if="status === 'failed'" class="np-encyclopedia-failure">
    <span>{{ t('player.encyclopedia_failed') }}</span>
    <button type="button" class="np-more-text-btn" @click="load">
      <span class="material-symbols-rounded">refresh</span>
      {{ t('player.retry') }}
    </button>
  </div>

  <div v-else-if="data" class="np-encyclopedia">
    <section v-for="section in sections" :key="section.id" class="np-encyclopedia-card">
      <h5 class="np-encyclopedia-card-title">
        <span class="material-symbols-rounded">{{ section.icon }}</span>
        {{ t(section.titleKey) }}
      </h5>

      <template v-if="section.id === 'artist' && data.artist">
        <button type="button" class="np-encyclopedia-artist" @click="openArtist(data.artist)">
          <img
            v-if="data.artist.picUrl"
            :src="toHttpsImageUrl(data.artist.picUrl)"
            class="np-encyclopedia-avatar"
            alt=""
            loading="lazy"
            referrerpolicy="no-referrer"
          />
          <span v-else class="np-encyclopedia-avatar material-symbols-rounded filled" aria-hidden="true">person</span>
          <span class="np-encyclopedia-artist-text">
            <strong>{{ data.artist.name }}</strong>
            <small v-if="artistCountsText(data.artist)">{{ artistCountsText(data.artist) }}</small>
          </span>
          <span class="material-symbols-rounded np-more-chevron">chevron_right</span>
        </button>
        <ExpandableText v-if="data.artist.briefDesc" class="np-encyclopedia-brief" :text="data.artist.briefDesc" :lines="4" />
        <p v-else class="np-encyclopedia-brief">{{ t('player.encyclopedia_empty') }}</p>
      </template>

      <template v-for="(row, index) in section.rows" :key="index">
        <div v-if="row.labelKey || row.label" class="np-encyclopedia-row">
          <span>{{ row.labelKey ? t(row.labelKey) : row.label }}</span>
          <strong>{{ row.value }}</strong>
        </div>
        <div v-else class="np-encyclopedia-entry">
          <strong>{{ row.value }}</strong>
          <span v-if="row.detail">{{ row.detail }}</span>
        </div>
      </template>
    </section>
    <p class="np-encyclopedia-note">{{ t('player.encyclopedia_source_note') }}</p>
  </div>
</template>

<style scoped lang="scss">
.np-encyclopedia {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.np-encyclopedia-card {
  padding: 10px 12px;
  border-radius: 16px;
  background: rgba(255, 255, 255, 0.07);
  border: 1px solid rgba(255, 255, 255, 0.08);
}

.np-encyclopedia-card-title {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 4px;
  color: rgba(255, 255, 255, 0.88);
  font-size: var(--fs-13);
  font-weight: 650;

  .material-symbols-rounded { font-size: 18px; opacity: 0.8; }
}

.np-encyclopedia-row {
  display: flex;
  gap: 12px;
  padding: 7px 0;
  border-bottom: 1px solid rgba(255, 255, 255, 0.05);
  font-size: var(--fs-12);

  &:last-child { border-bottom: none; }

  span {
    flex: 0 0 72px;
    color: rgba(255, 255, 255, 0.5);
  }

  strong {
    flex: 1;
    min-width: 0;
    color: rgba(255, 255, 255, 0.85);
    font-weight: 600;
    overflow-wrap: anywhere;
  }
}

.np-encyclopedia-entry {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 7px 0;
  font-size: var(--fs-12);

  strong { color: rgba(255, 255, 255, 0.85); font-weight: 600; }
  span { color: rgba(255, 255, 255, 0.55); }
}

.np-encyclopedia-artist {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  padding: 6px 4px;
  border-radius: 12px;
  text-align: left;
  transition: background 0.15s;

  &:hover { background: rgba(255, 255, 255, 0.06); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
}

.np-encyclopedia-avatar {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 44px;
  height: 44px;
  border-radius: 50%;
  object-fit: cover;
  background: rgba(255, 255, 255, 0.1);
  color: rgba(255, 255, 255, 0.6);
  font-size: 24px;
}

.np-encyclopedia-artist-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;

  strong {
    color: rgba(255, 255, 255, 0.92);
    font-size: var(--fs-14);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  small { color: rgba(255, 255, 255, 0.55); font-size: var(--fs-12); }
}

.np-encyclopedia-brief {
  margin: 6px 4px 2px;
  color: rgba(255, 255, 255, 0.6);
  font-size: var(--fs-12);
  line-height: 1.6;
}

.np-encyclopedia-failure {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 4px;
  color: rgba(255, 255, 255, 0.6);
  font-size: var(--fs-13);
}

.np-encyclopedia-note {
  margin: 2px 4px 8px;
  color: rgba(255, 255, 255, 0.4);
  font-size: var(--fs-11);
}
</style>
