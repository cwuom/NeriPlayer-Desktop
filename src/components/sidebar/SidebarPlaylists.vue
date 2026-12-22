<script setup lang="ts">
// 侧栏里的歌单：任何页面都能直接点开，右键可收藏、复制链接；侧栏收成图标栏时只留封面
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter, type RouteLocationRaw } from 'vue-router'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import CollectionContextMenu from '@/components/CollectionContextMenu.vue'
import { buildSidebarPlaylists, keepListedOrder, type SidebarPlaylist } from '@/modules/library/sidebarPlaylists'
import { useAuthStore } from '@/stores/auth'
import { useContinuePlaylistsStore } from '@/stores/continuePlaylists'
import { useRecommendStore } from '@/stores/recommend'
import { useSettingsStore } from '@/stores/settings'

defineProps<{ collapsed: boolean }>()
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

const hrefOf = (target: RouteLocationRaw) => router.resolve(target).href
const currentKey = computed(() => playlists.value.find(item => router.resolve(item.target.route).path === route.path)?.key ?? '')
watch(currentKey, key => { current.value = key !== '' }, { immediate: true })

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
        :class="{ active: item.key === currentKey }"
        :href="hrefOf(item.target.route)"
        :title="item.name"
        :aria-current="item.key === currentKey ? 'page' : undefined"
        @click.prevent="router.push(item.target.route)"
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
  gap: 10px;
  height: 34px;
  padding: 0 10px 0 9px;
  border-radius: var(--radius-sm);
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
  transition: background var(--duration-short) var(--ease-standard), color var(--duration-short) var(--ease-standard);

  &::before {
    content: '';
    position: absolute;
    left: 0;
    top: 9px;
    bottom: 9px;
    width: var(--needle-width);
    border-radius: 2px;
    background: var(--md-primary);
    transform: scaleY(0);
    transition: transform 220ms var(--ease-emphasized);
  }

  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  &:active { background: var(--state-pressed); }
  &.active {
    background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
    color: var(--md-on-surface);
    font-weight: 600;
    &::before { transform: none; }
  }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.playlist-cover {
  position: relative;
  display: grid;
  place-items: center;
  flex: 0 0 24px;
  height: 24px;
  overflow: hidden;
  border-radius: var(--radius-xs);
  background: var(--md-surface-variant);

  .material-symbols-rounded { font-size: 15px; opacity: 0.5; }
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
  text-align: left;
  .material-symbols-rounded { font-size: 16px; }
  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
}

:global(html.sidebar-collapsed .sidebar-playlist) { justify-content: center; height: 40px; padding: 0; }
:global(html.sidebar-collapsed .sidebar-playlist .playlist-cover) { flex-basis: 30px; height: 30px; }
</style>
