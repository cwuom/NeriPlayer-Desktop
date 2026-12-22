<script setup lang="ts">
// 侧栏里的歌单：任何页面都能直接点开，右键可收藏、复制链接；侧栏收成图标栏时只留封面
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter, type RouteLocationRaw } from 'vue-router'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import CollectionContextMenu from '@/components/CollectionContextMenu.vue'
import { departCover } from '@/modules/layout/pageCoverFlight'
import { buildSidebarPlaylists, keepListedOrder, samePlaylistPage, type SidebarPlaylist } from '@/modules/library/sidebarPlaylists'
import { useAuthStore } from '@/stores/auth'
import { useContinuePlaylistsStore } from '@/stores/continuePlaylists'
import { useRecommendStore } from '@/stores/recommend'
import { useSettingsStore } from '@/stores/settings'

defineProps<{ collapsed: boolean }>()
/** 列表里的歌单变了，并且已经画到页面上 */
const emit = defineEmits<{ listed: [] }>()
/** 当前页就是列表里的某个歌单；此时上面的「音乐库」不再点亮，「你在这里」只标一处 */
const current = defineModel<boolean>('current', { required: true })

const recent = useContinuePlaylistsStore()
const recommend = useRecommendStore()
const settings = useSettingsStore()
const auth = useAuthStore()
const router = useRouter()
const route = useRoute()
const { t } = useI18n()
const menuRef = ref<InstanceType<typeof CollectionContextMenu> | null>(null)

// B 站收藏夹在音乐库里单独看；YouTube 歌单随国际化开关显示，和首页一致
const owned = computed(() => Object.fromEntries(Object.entries(recommend.userPlaylists)
  .filter(([platform]) => platform !== 'bilibili' && (platform !== 'youtube' || settings.internationalizationEnabled))))

const playlists = ref<SidebarPlaylist[]>([])
watch(() => buildSidebarPlaylists(recent.playlists, owned.value), next => {
  playlists.value = keepListedOrder(playlists.value.map(item => item.key), next)
}, { immediate: true })
watch(playlists, () => emit('listed'), { flush: 'post' })

const hrefOf = (target: RouteLocationRaw) => router.resolve(target).href
const currentKey = computed(() => playlists.value.find(item => samePlaylistPage(router.resolve(item.target.route), route))?.key ?? '')
watch(currentKey, key => { current.value = key !== '' }, { immediate: true })

function openPlaylist(event: MouseEvent, item: SidebarPlaylist) {
  const target = router.resolve(item.target.route)
  if (samePlaylistPage(target, route)) return
  // 路径相同时页面不重新挂载，封面没有地方可落
  if (target.path !== route.path) {
    departCover((event.currentTarget as HTMLElement).querySelector('.playlist-cover'), route.path, target.path, true)
  }
  void router.push(target)
}

function openMenu(event: MouseEvent, item: SidebarPlaylist) {
  menuRef.value?.open(event, item.target, item.favorite)
}

onMounted(() => void recent.start())
watch(() => auth.netease.loggedIn, loggedIn => {
  if (loggedIn) void recommend.ensureUserPlaylists('netease')
}, { immediate: true })
</script>

<template>
  <ul v-if="playlists.length" class="sidebar-playlists" role="list" :aria-label="t('nav.section_playlists')">
    <li v-for="item in playlists" :key="item.key">
      <a
        class="sidebar-playlist"
        data-rove
        data-glide
        :data-glide-active="item.key === currentKey ? '' : undefined"
        :class="{ active: item.key === currentKey }"
        :href="hrefOf(item.target.route)"
        :title="item.name"
        :aria-current="item.key === currentKey ? 'page' : undefined"
        @click.prevent="openPlaylist($event, item)"
        @contextmenu="openMenu($event, item)"
      >
        <span class="playlist-cover">
          <span class="material-symbols-rounded" aria-hidden="true">queue_music</span>
          <BilibiliCoverImage v-if="item.coverUrl" :src="item.coverUrl" loading="lazy" />
        </span>
        <span v-if="!collapsed" class="playlist-name">{{ item.name }}</span>
      </a>
    </li>
  </ul>
  <button v-else-if="recent.failed && !collapsed" type="button" class="sidebar-retry" @click="recent.load()">
    <span class="material-symbols-rounded" aria-hidden="true">refresh</span>{{ t('nav.playlists_failed') }}
  </button>
  <p v-else-if="!recent.loading && !collapsed" class="sidebar-empty">{{ t('nav.playlists_empty') }}</p>
  <CollectionContextMenu ref="menuRef" />
</template>

<style scoped lang="scss">
.sidebar-playlists {
  list-style: none;
  display: flex;
  flex-direction: column;
}

.sidebar-playlist {
  position: relative;
  display: flex;
  align-items: center;
  gap: 11px;
  height: 44px;
  padding: 0 12px 0 7px;
  border-radius: 12px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
  font-weight: 500;
  transition: color 180ms ease-out;

  &:hover { color: var(--md-on-surface); .playlist-cover { transform: scale(1.06); } }
  &:active .playlist-cover { transform: scale(0.94); }
  &.active { color: var(--md-primary); font-weight: 600; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.playlist-cover {
  position: relative;
  display: grid;
  place-items: center;
  flex: 0 0 32px;
  height: 32px;
  overflow: hidden;
  border-radius: 9px;
  background: var(--md-surface-container-highest);
  transition: transform 300ms var(--spring-pop);

  .material-symbols-rounded { font-size: 17px; opacity: 0.5; }
  :deep(img) { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
}

.playlist-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sidebar-retry,
.sidebar-empty {
  padding: 6px 10px;
  font-size: var(--fs-12);
  line-height: 1.5;
  color: var(--md-on-surface-variant);
}

.sidebar-retry {
  display: flex;
  align-items: center;
  gap: 6px;
  border-radius: 12px;
  text-align: left;
  .material-symbols-rounded { font-size: 16px; }
  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
}

:global(html.sidebar-collapsed .sidebar-playlist) { justify-content: center; height: 48px; padding: 0; }
:global(html.sidebar-collapsed .sidebar-playlist .playlist-cover) { flex-basis: 36px; height: 36px; }
</style>
