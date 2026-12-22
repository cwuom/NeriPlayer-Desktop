<script setup lang="ts">
// 更多面板的播放统计子视图（对齐 Android PlaybackStatsAction）：这首歌的次数、时长、首次播放与音乐情绪
import { computed, onBeforeUnmount, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { usePlaybackStatsStore, type TrackStat } from '@/stores/playbackStats'
import { useSettingsStore } from '@/stores/settings'
import type { TrackMood } from '@/modules/insight/musicMood'
import { fetchTrackMoods } from '@/modules/insight/trackMoodApi'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import MoodGlyph from '@/components/stats/MoodGlyph.vue'
import { useStatsFormat } from '@/components/stats/useStatsFormat'
import { useDelayedFlag } from '@/composables/useDelayedFlag'
import { useNowPlayingSheetContext } from '../sheetContext'

const log = createLogger('now-playing')
const player = usePlayerStore()
const stats = usePlaybackStatsStore()
const settings = useSettingsStore()
const { t } = useI18n()
const { number, percent, durationParts, dateTime } = useStatsFormat()
const { goBackToMain } = useNowPlayingSheetContext()

const status = shallowRef<'loading' | 'ready' | 'empty' | 'failed'>('loading')
const stat = shallowRef<TrackStat | null>(null)
const mood = shallowRef<TrackMood | null>(null)
// 读取通常只要几毫秒，「加载中」闪一下反而像卡了；慢了才显示
const showLoading = useDelayedFlag(computed(() => status.value === 'loading'), 250)
// 快速切歌时旧请求晚回来，按序号丢弃，不把上一首的统计显示到新歌上
let requestToken = 0

async function load() {
  const track = player.currentTrack
  const token = ++requestToken
  // 切歌时不清空，免得面板先塌一下再撑开
  if (!stat.value) status.value = 'loading'
  try {
    const found = track ? await stats.trackTotal(track) : null
    // 情绪和次数一起出现，面板不用长两次
    const foundMood = found && token === requestToken ? await findMood(found.identityKey) : null
    if (token !== requestToken) return
    stat.value = found
    mood.value = foundMood
    status.value = found ? 'ready' : 'empty'
  } catch (error) {
    if (token !== requestToken) return
    log.warn('track stats load failed:', summarizeLogError(error))
    stat.value = null
    status.value = 'failed'
  }
}

/** 情绪只是补充，读不到不影响其余统计 */
async function findMood(identityKey: string): Promise<TrackMood | null> {
  if (!settings.trackMoodEnabled) return null
  try {
    return (await fetchTrackMoods([identityKey], settings.trackInsightSource))[identityKey] ?? null
  } catch (error) {
    log.warn('track mood load failed:', summarizeLogError(error))
    return stat.value?.identityKey === identityKey ? mood.value : null
  }
}

watch(() => player.currentTrack && `${player.currentTrack.source}:${player.currentTrack.id}`, () => { void load() }, { immediate: true })
// 第一次听的歌切过来时还没有记录，要等这一段收听入库才有
watch(() => stats.recorded, () => { void load() })
onBeforeUnmount(() => { requestToken += 1 })

const moodSources = computed(() => {
  if (!mood.value) return ''
  const sources = [mood.value.source, mood.value.supplement].filter(source => source !== null)
  return [...new Set(sources)].map(source => t(`settings.track_insight_source_${source}`)).join(' + ')
})
</script>

<template>
  <div class="np-more-sub-header">
    <button class="np-more-back" :aria-label="t('common.back')" @click="goBackToMain()">
      <span class="material-symbols-rounded">arrow_back</span>
    </button>
    <h4 class="np-more-title">{{ t('stats.title') }}</h4>
  </div>

  <div v-if="status === 'loading'" class="np-more-status" role="status">{{ showLoading ? t('common.loading') : '' }}</div>
  <div v-else-if="status === 'empty'" class="np-more-status">{{ t('stats.empty') }}</div>
  <div v-else-if="status === 'failed'" class="np-more-status">
    <span>{{ t('player.load_failed') }}</span>
    <button type="button" class="np-more-text-btn" @click="load">
      <span class="material-symbols-rounded">refresh</span>
      {{ t('player.retry') }}
    </button>
  </div>

  <div v-else-if="stat" class="np-stats">
    <dl class="np-stats-figures">
      <div>
        <dt>{{ t('stats.play_count') }}</dt>
        <dd>{{ number(stat.playCount) }}</dd>
      </div>
      <div>
        <dt>{{ t('stats.listen_time') }}</dt>
        <dd>
          <template v-for="part in durationParts(stat.totalListenMs)" :key="part.unit">{{ part.value }}<small>{{ part.unit }}</small></template>
        </dd>
      </div>
      <div v-if="stat.firstPlayedAt > 0" class="np-stats-first">
        <dt>{{ t('stats.sort_first_played') }}</dt>
        <dd>{{ dateTime(stat.firstPlayedAt) }}</dd>
      </div>
    </dl>

    <section v-if="mood" class="np-stats-mood">
      <h5>{{ t('stats.mood_title') }}</h5>
      <ul v-if="mood.moods.length" class="np-stats-moods">
        <li v-for="share in mood.moods" :key="share.mood">
          <MoodGlyph :mood="share.mood" />
          {{ t(`mood.${share.mood}`) }}
          <span>{{ percent(share.weight) }}</span>
        </li>
      </ul>
      <ul v-if="mood.tags.length || mood.bpm" class="np-stats-tags">
        <li v-for="tag in mood.tags" :key="tag">{{ tag }}</li>
        <li v-if="mood.bpm">{{ mood.bpm }} BPM</li>
      </ul>
      <p>{{ t('stats.mood_source', { source: moodSources }) }}</p>
    </section>
  </div>
</template>

<style scoped lang="scss">
/* 面板始终是深色，情绪色取深色主题的明度 */
.np-stats {
  --mood-lightness: 0.8;

  display: flex;
  flex-direction: column;
  gap: 22px;
  padding: 4px 4px 8px;
}

.np-stats-figures {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 20px 16px;
  margin: 0;

  dt {
    font-size: var(--fs-12);
    color: rgb(255 255 255 / 0.56);
  }

  dd {
    margin: 2px 0 0;
    font-size: 30px;
    font-weight: 650;
    line-height: 1.2;
    font-variant-numeric: tabular-nums;
    color: rgb(255 255 255 / 0.94);
  }

  small {
    margin: 0 6px 0 3px;
    font-size: var(--fs-13);
    font-weight: 550;
    color: rgb(255 255 255 / 0.66);
  }
}

.np-stats-first {
  grid-column: 1 / -1;

  dd { font-size: var(--fs-15); font-weight: 550; line-height: 1.5; }
}

.np-stats-mood {
  h5 {
    margin: 0 0 10px;
    font-size: var(--fs-13);
    font-weight: 650;
    color: rgb(255 255 255 / 0.88);
  }

  p {
    margin: 12px 0 0;
    font-size: var(--fs-11);
    color: rgb(255 255 255 / 0.5);
  }
}

.np-stats-moods,
.np-stats-tags {
  display: flex;
  flex-wrap: wrap;
  margin: 0;
  padding: 0;
  list-style: none;
}

.np-stats-moods {
  gap: 8px 18px;
  font-size: var(--fs-13);
  font-weight: 550;
  color: rgb(255 255 255 / 0.9);

  li { display: inline-flex; align-items: center; gap: 7px; }
  span { font-variant-numeric: tabular-nums; font-weight: 450; color: rgb(255 255 255 / 0.56); }
}

.np-stats-tags {
  gap: 6px;
  margin-top: 12px;

  li {
    padding: 3px 10px;
    border-radius: var(--radius-full);
    background: rgb(255 255 255 / 0.08);
    font-size: var(--fs-12);
    color: rgb(255 255 255 / 0.76);
  }
}
</style>
