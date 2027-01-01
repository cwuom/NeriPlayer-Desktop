<script setup lang="ts">
// 应用自己的首页，按用户排好的栏目依次往下
import { computed, onActivated, onDeactivated, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import CollectionContextMenu from '@/components/CollectionContextMenu.vue'
import TrackContextMenu from '@/components/TrackContextMenu.vue'
import DailyCard from './DailyCard.vue'
import HomeCard from './HomeCard.vue'
import HomeShelf from './HomeShelf.vue'
import HomeTopbar from './HomeTopbar.vue'
import HomeTrackList from './HomeTrackList.vue'
import RoamingCard from './RoamingCard.vue'
import GlidePill from '@/components/ui/GlidePill.vue'
import ModPlaceCards from '@/components/mods/places/ModPlaceCards.vue'
import { useHomeSections, type HomeCardItem, type HomeSectionView } from '@/composables/useHomeSections'
import { BILI_MUSIC_RANK_TYPES, createBiliMusicHome } from '@/modules/bilibili/biliMusicHome'
import { homeSectionFailureText } from '@/modules/search/neteaseFailure'
import { useAuthStore } from '@/stores/auth'
import { useContinuePlaylistsStore } from '@/stores/continuePlaylists'
import { useHomeFeedStore } from '@/stores/homeFeed'
import { useLibraryStore } from '@/stores/library'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { useRecommendStore } from '@/stores/recommend'
import { useSettingsStore } from '@/stores/settings'

const router = useRouter()
const player = usePlayerStore()
const library = useLibraryStore()
const auth = useAuthStore()
const recommend = useRecommendStore()
const homeFeed = useHomeFeedStore()
const continuePlaylists = useContinuePlaylistsStore()
const settings = useSettingsStore()
const { t, locale } = useI18n()

const homeActive = ref(true)
const showCustomize = ref(false)

// B 站音乐榜和音乐热门与网易云首页一样只在非国际化模式下显示（对齐 Android）
const biliMusic = createBiliMusicHome()
const showBiliMusic = computed(() => !settings.internationalizationEnabled)
const { blocks, views, youtubeSections } = useHomeSections(biliMusic)
const viewsOf = (ids: string[]) => ids.flatMap(id => views.value.get(id) ?? [])
/** 有名次的榜单 */
const RANKED = new Set(['top_soaring', 'top_hot', 'top_new', 'bili_music_rank'])

let neteaseSessionRevision = 0

function refreshNeteaseHome(force = false) {
  const accountKey = JSON.stringify([auth.netease.nickname, auth.netease.avatarUrl, neteaseSessionRevision])
  if (settings.internationalizationEnabled || !homeActive.value) {
    homeFeed.deactivate(auth.netease.loggedIn, accountKey)
    return
  }
  void homeFeed.refresh(auth.netease.loggedIn, accountKey, force)
}

watch([() => settings.internationalizationEnabled, () => auth.netease], (_, previous) => {
  const accountChanged = Boolean(previous?.[1] && previous[1] !== auth.netease)
  if (accountChanged) neteaseSessionRevision++
  refreshNeteaseHome(accountChanged)
}, { immediate: true })

watch(showBiliMusic, show => {
  if (show) void biliMusic.refresh()
  else biliMusic.reset()
}, { immediate: true })

onActivated(() => {
  homeActive.value = true
  refreshNeteaseHome()
  if (showBiliMusic.value) void biliMusic.refresh()
})
onDeactivated(() => {
  homeActive.value = false
  homeFeed.deactivate()
})
onUnmounted(() => homeFeed.deactivate())

// 启动时恢复上次扫描；歌单先显示缓存，本次启动第一次用到时在后台刷新
onMounted(() => {
  void library.ensureStarted()
  void continuePlaylists.start()
})
watch(() => auth.netease.loggedIn, loggedIn => {
  if (loggedIn) void recommend.ensureUserPlaylists('netease')
}, { immediate: true })
watch(() => auth.bilibili.loggedIn, loggedIn => {
  if (loggedIn) void recommend.ensureUserPlaylists('bilibili')
}, { immediate: true })

// 首页 YouTube 推荐随国际化开关显示，未登录时取游客首页（对齐 Android：只看国际化开关）。
// 换号由 auth 的 notifyAuthChanged 作废缓存。这里不能拿账号对象换没换来判断：
// 启动时的登录态检查和资料刷新都会换掉它，那样每次启动都会清空缓存的 YouTube 歌单。
// 首页要等登录态查完再拉，否则登录用户启动时会先拿到一份游客首页
watch([() => settings.internationalizationEnabled, () => auth.statusChecked, () => auth.youtube], ([enabled, checked]) => {
  if (!enabled || !checked) return
  if (auth.youtube.loggedIn) void recommend.ensureUserPlaylists('youtube')
  void recommend.ensureHomeFeed(auth.youtube.loggedIn)
}, { immediate: true })

const domesticLoading = computed(() => Object.values(homeFeed.sections).some(section => section.loading)
  || biliMusic.state.rank.loading || biliMusic.state.hot.loading)
const refreshing = computed(() => settings.internationalizationEnabled ? recommend.homeFeedLoading : domesticLoading.value)

function refreshHome() {
  void continuePlaylists.load()
  refreshNeteaseHome(true)
  if (settings.internationalizationEnabled) {
    if (auth.statusChecked) void recommend.fetchHomeFeed(auth.youtube.loggedIn)
    return
  }
  void biliMusic.refresh(true)
  if (auth.bilibili.loggedIn) void recommend.fetchUserPlaylists('bilibili')
}

/** YouTube 首页在列表末尾的加载、失败和空状态 */
const youtubeStatus = computed(() => {
  if (!settings.internationalizationEnabled) return null
  if (recommend.homeFeedLoading || recommend.homeFeedLoadingMore) return { text: t('player.loading'), loading: true, retry: null }
  if (!youtubeSections.value.length) {
    return { text: t('home.no_recommendations'), loading: false, retry: () => void recommend.fetchHomeFeed(auth.youtube.loggedIn) }
  }
  return recommend.homeFeedLoadMoreError
    ? { text: t('home.recommend_load_failed'), loading: false, retry: () => void recommend.retryHomeFeedContinuation() } : null
})

const biliRankPeriod = computed(() => {
  const period = biliMusic.state.rankPeriod
  if (!period?.periodNumber) return null
  const updated = period.publishTimeSec > 0
    ? new Intl.DateTimeFormat(locale.value, { dateStyle: 'medium' }).format(new Date(period.publishTimeSec * 1000)) : ''
  return {
    label: t('home.bili_music_rank_period', { period: period.periodNumber }),
    updated: updated ? t('home.bili_music_rank_updated', { time: updated }) : undefined,
  }
})

function shelfError(section: HomeSectionView): string {
  if (!section.state.error || section.state.hidden) return ''
  const failure = homeSectionFailureText(section.state.error)
  return t(failure.key, failure.params ?? {})
}

function playSection(section: HomeSectionView, songs: TrackInfo[], index: number) {
  const song = songs[index]
  if (!song) return
  if (section.single) void player.play(song)
  else player.playAll(songs, song.id, song.playlistKey)
}

// 右键菜单里的「播放」与点击行为一致
const trackMenuRef = ref<InstanceType<typeof TrackContextMenu> | null>(null)
const collectionMenuRef = ref<InstanceType<typeof CollectionContextMenu> | null>(null)
let playFromMenu: (() => void) | null = null

function openSongMenu(section: HomeSectionView, event: MouseEvent, songs: TrackInfo[], index: number) {
  playFromMenu = () => playSection(section, songs, index)
  trackMenuRef.value?.open(event, songs[index])
}

function openMore(section: HomeSectionView) {
  if (section.more) void router.push(section.more)
}

function openCard(card: HomeCardItem) {
  void router.push(card.target.route)
}
</script>

<template>
  <div class="home-view">
    <div class="home-inner">
      <HomeTopbar v-model:customizing="showCustomize" :refreshing="refreshing" @refresh="refreshHome" />
      <h1 class="home-heading">{{ t('nav.home') }}</h1>
      <ModPlaceCards class="home-mod-cards" place="home" />

      <TransitionGroup tag="div" name="home-block" appear class="home-blocks">
        <div v-for="(block, order) in blocks" :key="block.key" class="home-block" :style="{ '--order': Math.min(order, 6) }">
          <div v-if="block.shape === 'feature'" class="features">
            <template v-for="id in block.sections" :key="id">
              <RoamingCard v-if="id === 'private_fm'" />
              <DailyCard
                v-for="section in id === 'private_fm' ? [] : viewsOf([id])"
                :key="section.id"
                :title="section.title"
                :note="section.note"
                :section="section.state"
                @more="openMore(section)"
                @retry="section.retry()"
                @play="(songs, index) => playSection(section, songs, index)"
                @song-menu="(event, songs, index) => openSongMenu(section, event, songs, index)"
              />
            </template>
          </div>
          <!-- 相邻的歌曲列表并排，窗口越宽一行放得越多 -->
          <div v-else-if="block.shape === 'songs'" class="track-lists" :data-count="block.sections.length">
            <HomeTrackList
              v-for="section in viewsOf(block.sections)"
              :key="section.id"
              :title="section.title"
              :note="section.note"
              :section="section.state"
              :single="section.single"
              :boxed="block.sections.length > 1"
              :ranked="RANKED.has(section.id)"
              :more-label="section.more ? t('home.more') : undefined"
              @more="openMore(section)"
              @retry="section.retry()"
              @play="(songs, index) => playSection(section, songs, index)"
              @song-menu="(event, songs, index) => openSongMenu(section, event, songs, index)"
            >
              <template v-if="section.id === 'bili_music_rank'" #actions>
                <div class="rank-types" role="group" :aria-label="section.title">
                  <GlidePill :follow="String(biliMusic.state.rankType)" />
                  <button
                    v-for="option in BILI_MUSIC_RANK_TYPES"
                    :key="option.type"
                    type="button"
                    class="rank-type"
                    :data-glide-active="biliMusic.state.rankType === option.type ? '' : undefined"
                    :class="{ active: biliMusic.state.rankType === option.type }"
                    :aria-pressed="biliMusic.state.rankType === option.type"
                    @click="biliMusic.selectRankType(option.type)"
                  >{{ t(option.labelKey) }}</button>
                </div>
                <span v-if="biliRankPeriod" class="rank-period" :title="biliRankPeriod.updated">{{ biliRankPeriod.label }}</span>
              </template>
            </HomeTrackList>
          </div>
          <HomeShelf
            v-for="section in block.shape === 'shelf' ? viewsOf(block.sections) : []"
            :key="section.id"
            :title="section.title"
            :more-label="section.more && section.cards.length ? t('home.more') : undefined"
            :loading="section.state.loading && !section.cards.length"
            :error-text="shelfError(section)"
            @more="openMore(section)"
            @retry="section.retry()"
          >
            <HomeCard
              v-for="card in section.cards"
              :key="card.key"
              :name="card.name"
              :cover-url="card.coverUrl"
              :meta="card.meta"
              :round="card.round"
              @open="openCard(card)"
              @contextmenu="collectionMenuRef?.open($event, card.target, card.favorite)"
            />
          </HomeShelf>
        </div>
      </TransitionGroup>

      <div v-if="youtubeStatus" class="section-state" role="status">
        <span v-if="youtubeStatus.loading" class="material-symbols-rounded spinning" aria-hidden="true">progress_activity</span>
        <span>{{ youtubeStatus.text }}</span>
        <button v-if="youtubeStatus.retry" type="button" class="section-state-action" @click="youtubeStatus.retry()">{{ t('player.retry') }}</button>
      </div>
      <div v-else-if="!blocks.length" class="section-state">
        <span>{{ t('home.layout.empty') }}</span>
        <button type="button" class="section-state-action" @click="showCustomize = true">{{ t('home.customize') }}</button>
      </div>
    </div>

    <TrackContextMenu ref="trackMenuRef" @play="playFromMenu?.()" />
    <CollectionContextMenu ref="collectionMenuRef" />
  </div>
</template>

<style scoped lang="scss">
/* 首页：吸顶搜索栏下面直接是内容，按用户排好的栏目依次往下。
   所有列数按容器宽度而非窗口宽度计算，侧栏拖宽、收起都跟着变 */
.home-view {
  --home-gutter: clamp(18px, 2.6vw, 36px);
  container-type: inline-size;
  /* 切页淡入时整页 opacity < 1 会自成层叠上下文，若层级不高于 .content-drag-strip（z-index: 1），
     淡入全程吸顶栏都被拖动条的毛玻璃盖住，动画结束才突然冒出来；固定压在拖动条之上 */
  position: relative;
  z-index: 2;
  min-height: 100%;
  padding: 0 var(--home-gutter) 40px;
  user-select: none;
  -webkit-user-select: none;
}

.home-inner {
  max-width: 1680px;
  margin: 0 auto;
}

.home-heading {
  position: absolute;
  width: 1px;
  height: 1px;
  margin: -1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}

.home-blocks {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 32px;
  padding-top: 12px;
}

.home-mod-cards { padding: 12px 0 8px; }

/* 打开首页时各栏从上到下依次浮上来 */
.home-block { min-width: 0; }
.home-block-move { transition: transform 420ms var(--spring-soft); }
.home-block-enter-active {
  transition: opacity 320ms ease-out, transform 560ms var(--spring-soft);
  transition-delay: calc(var(--order) * 45ms);
}
.home-block-enter-from { opacity: 0; transform: translateY(22px); }

.features { display: grid; gap: 20px; }
@container (min-width: 860px) {
  .features { grid-template-columns: repeat(auto-fit, minmax(380px, 1fr)); }
}

/* 两列时落单的最后一个占满整行，不留半边空白 */
.track-lists {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 20px;
}
@container (min-width: 680px) {
  .track-lists:not([data-count='1']) { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .track-lists > :last-child:nth-child(odd) { grid-column: 1 / -1; }
}
@container (min-width: 980px) {
  .track-lists[data-count='3'] {
    grid-template-columns: repeat(3, minmax(0, 1fr));
    > :last-child { grid-column: auto; }
  }
}
@container (min-width: 1320px) {
  .track-lists[data-count='4'] { grid-template-columns: repeat(4, minmax(0, 1fr)); }
}

/* ---------- B 站音乐榜类型 ---------- */
.rank-types {
  --glide-radius: 13px;
  position: relative;
  display: flex;
  flex-shrink: 0;
  margin-left: 4px;
}

.rank-type {
  position: relative;
  height: 26px;
  padding: 0 11px;
  border-radius: 13px;
  font-size: var(--fs-12);
  font-weight: 550;
  white-space: nowrap;
  color: var(--md-on-surface-variant);
  transition: color 160ms ease-out;

  &:hover { color: var(--md-on-surface); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
  &.active { color: var(--md-primary); }
}

.rank-period {
  min-width: 0;
  overflow: hidden;
  font-size: var(--fs-12);
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--md-on-surface-variant);
}

/* ---------- 状态行 ---------- */
.section-state {
  display: flex;
  align-items: center;
  gap: 10px;
  min-height: 56px;
  margin-top: 20px;
  font-size: var(--fs-13);
  color: var(--md-on-surface-variant);
  .spinning { font-size: 18px; }
}

.section-state-action {
  height: 30px;
  padding: 0 14px;
  border-radius: 15px;
  font-size: var(--fs-12);
  font-weight: 600;
  color: var(--md-on-surface);
  background: color-mix(in srgb, var(--md-on-surface) 8%, transparent);
  transition: background 150ms ease-out;
  &:hover { background: color-mix(in srgb, var(--md-on-surface) 13%, transparent); }
}

.spinning { animation: spin 1s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }

@media (prefers-reduced-motion: reduce) {
  .home-block-move, .home-block-enter-active { transition: none; }
  .spinning { animation: none; }
}
</style>
