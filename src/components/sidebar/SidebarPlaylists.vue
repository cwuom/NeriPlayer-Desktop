<script setup lang="ts">
// 侧栏里的本地歌单：任何页面都能直接点开，顺序和音乐库一致；侧栏收成图标栏时只留封面
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import CollectionContextMenu from '@/components/CollectionContextMenu.vue'
import { localPlaylistDisplayName } from '@/modules/library/localPlaylists'
import { localPlaylist } from '@/modules/mods/app/collections'
import { useLocalPlaylistsStore } from '@/stores/localPlaylists'

const props = defineProps<{ collapsed: boolean; folded: boolean }>()
/** 列表里的歌单变了，并且已经画到页面上 */
const emit = defineEmits<{ listed: [] }>()
/** 当前页就是列表里的某个歌单；此时上面的「音乐库」不再点亮，「你在这里」只标一处 */
const current = defineModel<boolean>('current', { required: true })

const local = useLocalPlaylistsStore()
const router = useRouter()
const route = useRoute()
const { t } = useI18n()
const menuRef = ref<InstanceType<typeof CollectionContextMenu> | null>(null)

const playlists = computed(() => {
  const labels = { favorites: t('library.liked_songs'), localFiles: t('library.local_files') }
  return local.playlists.map((playlist) => {
    const target = { name: 'local-playlist', params: { id: playlist.id } }
    return {
      id: playlist.id, name: localPlaylistDisplayName(playlist, labels), coverUrl: playlist.cover_url ?? '',
      target, path: router.resolve(target).path, playlist,
    }
  })
})
watch([playlists, () => props.folded], () => emit('listed'), { flush: 'post' })

const currentId = computed(() => playlists.value.find(item => item.path === route.path)?.id ?? '')
// 折叠后歌单行看不见，改由「音乐库」表示当前位置
watch(() => currentId.value !== '' && !props.folded, here => { current.value = here }, { immediate: true })

onMounted(() => void local.start())
</script>

<template>
  <Transition name="playlists" @after-leave="emit('listed')">
    <div v-if="!folded">
      <ul v-if="playlists.length" class="sidebar-playlists" role="list" :aria-label="t('nav.section_playlists')">
        <li v-for="item in playlists" :key="item.id">
          <a
            class="sidebar-playlist"
            data-rove
            data-glide
            :data-glide-active="item.id === currentId ? '' : undefined"
            :class="{ active: item.id === currentId }"
            :href="item.path"
            :title="item.name"
            :aria-current="item.id === currentId ? 'page' : undefined"
            @click.prevent="router.push(item.target)"
            @contextmenu="menuRef?.open($event, { route: item.target, subject: localPlaylist(item.playlist, item.name) })"
          >
            <span class="playlist-cover">
              <span class="material-symbols-rounded" aria-hidden="true">queue_music</span>
              <BilibiliCoverImage v-if="item.coverUrl" :src="item.coverUrl" :thumbnail="[72, 72]" loading="lazy" />
            </span>
            <span v-if="!collapsed" class="playlist-name">{{ item.name }}</span>
          </a>
        </li>
      </ul>
      <button v-else-if="local.failed && !collapsed" type="button" class="sidebar-retry" @click="local.load()">
        <span class="material-symbols-rounded" aria-hidden="true">refresh</span>{{ t('nav.playlists_failed') }}
      </button>
      <p v-else-if="!local.loading && !collapsed" class="sidebar-empty">{{ t('nav.playlists_empty') }}</p>
    </div>
  </Transition>
  <CollectionContextMenu ref="menuRef" />
</template>

<style scoped lang="scss">
/* 这一组下面没有别的内容，自上而下揭开、收起即可，不用逐帧改高度。
   不能用位移：选中底色在展开的同时量行的位置，会量偏 */
.playlists-enter-active { transition: opacity 180ms ease-out, clip-path 260ms var(--ease-standard); }
.playlists-leave-active { transition: opacity 160ms ease-out, clip-path 180ms var(--ease-standard); pointer-events: none; }
.playlists-enter-from,
.playlists-leave-to { opacity: 0; clip-path: inset(0 0 100% 0); }
.playlists-enter-to,
.playlists-leave-from { clip-path: inset(0); }

@media (prefers-reduced-motion: reduce) {
  .playlists-enter-active,
  .playlists-leave-active,
  .sidebar-playlist { transition: none; }
}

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
  transition: color 180ms ease-out, padding 260ms var(--ease-emphasized);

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

/* 封面居中：57px = 侧栏左右内边距 20 + 边框 1 + 封面 36，写法同 SideNav 的图标 */
:global(html.sidebar-collapsed .sidebar-playlist) { height: 48px; padding: 0 calc((var(--sidebar-width) - 57px) / 2); }
:global(html.sidebar-collapsed .sidebar-playlist .playlist-cover) { flex-basis: 36px; height: 36px; }
</style>
