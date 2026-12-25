<script setup lang="ts">
// 媒体库的一个模组标签：账号里的歌单，收藏的专辑和关注的歌手
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import ServerCardGrid from '@/components/server/ServerCardGrid.vue'
import ModTabPage from '@/components/mods/places/ModTabPage.vue'
import { distinct, playlistGroups, type ModPage, type ModPlaylist, type ModTarget } from '@/modules/mods/source/collections'
import { offers } from '@/modules/mods/source/offers'
import { filterAndRank, searchValue } from '@/modules/search/textMatcher'
import { accountPlaylists, savedTargets } from '@/stores/mods/catalog'
import { canStartRadio, useModRadioStore } from '@/stores/mods/app/radio'
import { useModsStore } from '@/stores/mods'
import { canCreatePlaylist, useModPlaylistsStore } from '@/stores/mods/playlists'
import type { ModSourceTab } from '@/stores/mods/sources'
import ModListFooter from './ModListFooter.vue'
import ModLoginNotice from './ModLoginNotice.vue'
import ModPlaylistDialog from './ModPlaylistDialog.vue'
import { cardsOf, targetCard } from './modCards'
import { usePagedContent } from './usePagedContent'

const props = defineProps<{ tab: ModSourceTab, searchQuery: string }>()
const { t } = useI18n()
const mods = useModsStore()
const playlists = useModPlaylistsStore()
const radio = useModRadioStore()

type Shelf = 'playlist' | 'album' | 'artist'
const SHELVES: { id: Shelf, method: string, icon: string, label: string }[] = [
  { id: 'playlist', method: 'playlists', icon: 'queue_music', label: 'explore.kind_playlists' },
  { id: 'album', method: 'savedAlbums', icon: 'album', label: 'explore.kind_albums' },
  { id: 'artist', method: 'savedArtists', icon: 'person', label: 'explore.kind_artists' },
]

const entry = computed(() => props.tab.entries[0] ?? null)
const mod = computed(() => (entry.value ? mods.find(entry.value.modId) : null))
const shelves = computed(() => SHELVES.filter(({ method }) => offers(mod.value, method)))
const picked = ref<Shelf>('playlist')
/** 选过的这个音源没有时看第一类 */
const shelf = computed(() => shelves.value.find(({ id }) => id === picked.value) ?? shelves.value[0] ?? null)
const canCreate = computed(() => !!mod.value && canCreatePlaylist(mod.value))
const canRoam = computed(() => !!mod.value && canStartRadio(mod.value, null))
const roaming = computed(() => (entry.value ? radio.phaseOf(entry.value.modId) : 'off'))

interface Content { playlists: ModPlaylist[], targets: ModTarget[] }

async function load(page: number): Promise<ModPage<Content>> {
  const [source, kind] = [entry.value, shelf.value?.id]
  if (!source || !kind) return { value: { playlists: [], targets: [] }, hasMore: false }
  if (kind === 'playlist') return { value: { playlists: await accountPlaylists(source.modId), targets: [] }, hasMore: false }
  const { value, hasMore } = await savedTargets(source.modId, kind, page)
  return { value: { playlists: [], targets: value }, hasMore }
}

const key = () => (entry.value && shelf.value && !props.tab.page && entry.value.login !== 'missing'
  ? `${entry.value.id}|${entry.value.owner}|${shelf.value.id}` : null)
const { value: content, loading, error, hasMore, more, retry, refresh } = usePagedContent<Content>({
  key, load,
  join: (old, next) => ({ playlists: distinct([...old.playlists, ...next.playlists]), targets: distinct([...old.targets, ...next.targets]) }),
  size: value => value.playlists.length + value.targets.length,
})
watch(() => (entry.value ? playlists.revisions[entry.value.modId] : 0), refresh)

const query = computed(() => props.searchQuery.trim())
const groups = computed(() => playlistGroups(filterAndRank(query.value, content.value?.playlists ?? [], item => [searchValue(item.title)]))
  .map(group => ({ ...group, cards: cardsOf({ albums: [], artists: [], playlists: group.playlists }, t) })))
const targets = computed(() => filterAndRank(query.value, content.value?.targets ?? [], item => [searchValue(item.title), searchValue(item.subtitle)])
  .map(target => targetCard(target, t)))
const count = computed(() => (content.value ? content.value.playlists.length + content.value.targets.length : 0))
const noMatch = computed(() => count.value > 0 && !groups.value.length && !targets.value.length)

const creating = ref(false)
async function create(title: string) {
  if (entry.value && await playlists.create(entry.value.modId, title)) creating.value = false
}

function toggleRadio() {
  if (!entry.value) return
  if (roaming.value === 'off') radio.start({ id: entry.value.modId, seed: null, byScript: false })
  else radio.stop(entry.value.modId)
}
</script>

<template>
  <div class="mod-library">
    <template v-if="entry">
      <ModLoginNotice v-if="!tab.page || entry.login !== 'ready'" :entry="entry" library />
    </template>
    <ModTabPage v-if="tab.page" :tab="tab.page" />
    <template v-else-if="entry">
      <div class="server-bar">
        <template v-if="shelves.length > 1">
          <button
            v-for="item in shelves"
            :key="item.id"
            type="button"
            class="server-chip"
            :class="{ active: item.id === shelf?.id }"
            :aria-pressed="item.id === shelf?.id"
            @click="picked = item.id"
          >
            <span class="material-symbols-rounded">{{ item.icon }}</span><span>{{ t(item.label) }}</span>
          </button>
        </template>
        <span v-else class="mod-account">{{ entry.account ?? entry.name }}</span>
        <button v-if="canRoam" type="button" class="server-chip" :class="{ active: roaming !== 'off' }" :aria-pressed="roaming !== 'off'" @click="toggleRadio">
          <span class="material-symbols-rounded" :class="{ 'server-spin': roaming === 'starting' }">{{ roaming === 'starting' ? 'progress_activity' : 'radio' }}</span>
          <span>{{ t('explore.radio') }}</span>
        </button>
        <span class="server-bar-spacer" />
        <button v-if="canCreate" type="button" class="server-icon-btn" :title="t('library.create_playlist')" :aria-label="t('library.create_playlist')" @click="creating = true">
          <span class="material-symbols-rounded">add</span>
        </button>
        <button v-if="shelf" type="button" class="server-icon-btn" :disabled="loading" :title="t('server.refresh')" :aria-label="t('server.refresh')" @click="refresh">
          <span class="material-symbols-rounded" :class="{ 'server-spin': loading }">{{ loading ? 'progress_activity' : 'refresh' }}</span>
        </button>
      </div>

      <section v-for="{ group, cards } in groups" :key="group" class="mod-group">
        <h2 v-if="group" class="mod-group-title">{{ group }}<span>{{ cards.length }}</span></h2>
        <ServerCardGrid :cards="cards" :reset-key="`${key()}:${query}:${group}`" />
      </section>
      <ServerCardGrid v-if="targets.length" :cards="targets" :reset-key="`${key()}:${query}`" />
      <div v-if="noMatch" class="server-state">
        <span class="material-symbols-rounded">search_off</span>
        <p class="server-state-title">{{ t('player.no_results') }}</p>
      </div>
      <ModListFooter
        v-if="shelf && entry.login !== 'missing'"
        :loading="loading"
        :error="error"
        :has-more="hasMore"
        :has-content="count > 0"
        :empty="t('mods.browse_empty')"
        @more="more"
        @retry="retry"
      />
      <ModPlaylistDialog v-model:open="creating" :heading="t('library.create_playlist')" @save="create" />
    </template>
  </div>
</template>

<style scoped lang="scss">
@use '../../server/serverPane.scss' as pane;

@include pane.controls;
@include pane.states;

.mod-account {
  overflow: hidden;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.mod-group + .mod-group { margin-top: 24px; }

.mod-group-title {
  display: flex;
  align-items: baseline;
  gap: 8px;
  margin: 0 0 12px;
  font-size: calc(17px * var(--text-scale));
  font-weight: 700;

  > span { color: var(--md-on-surface-variant); font-size: var(--fs-13); font-weight: 500; }
}
</style>
