<script setup lang="ts">
// 模组音源的歌单和专辑：歌曲分页取，自己的歌单还能改名、移出歌曲和删除
import { computed, ref, useTemplateRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import ServerSongList from '@/components/server/ServerSongList.vue'
import ExpandableText from '@/components/ui/ExpandableText.vue'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import {
  albumLink, artistRoute, distinct, playlistLink, targetOfAlbum, targetOfPlaylist, type ModAlbum, type ModPage, type ModPlaylist,
} from '@/modules/mods/source/collections'
import { contentOwnerOf, offers } from '@/modules/mods/source/offers'
import { playableSongs } from '@/modules/mods/source/playable'
import type { InstalledMod } from '@/modules/mods/types'
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import { albumSongs, playlistSongs, type ModSongPage } from '@/stores/mods/catalog'
import { modPlaylistItems, useArranged } from '@/stores/mods/app/lists'
import { useModPlaylistsStore } from '@/stores/mods/playlists'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import ModBadges from './ModBadges.vue'
import ModDetailFrame from './ModDetailFrame.vue'
import ModListFooter from './ModListFooter.vue'
import ModPlaylistDialog from './ModPlaylistDialog.vue'
import ModSaveButton from './ModSaveButton.vue'
import ModShareButton from './ModShareButton.vue'
import { songCountText } from './modCards'
import { usePagedContent } from './usePagedContent'

type About = { playlist: ModPlaylist, album?: undefined } | { album: ModAlbum, playlist?: undefined }
const props = defineProps<{ mod: InstalledMod, opened: About }>()
const { t, locale } = useI18n()
const router = useRouter()
const player = usePlayerStore()
const edits = useModPlaylistsStore()

const openedId = computed(() => (props.opened.playlist ?? props.opened.album).id)
async function load(page: number): Promise<ModPage<ModSongPage<About>>> {
  const { playlist, album } = props.opened
  if (playlist) {
    const { value, hasMore } = await playlistSongs(playlist, page)
    return { value: { about: { playlist: value.about }, songs: value.songs }, hasMore }
  }
  const { value, hasMore } = await albumSongs(album, page)
  return { value: { about: { album: value.about }, songs: value.songs }, hasMore }
}
const { value: content, loading, error, hasMore, more, retry, refresh } = usePagedContent<ModSongPage<About>>({
  key: () => `${openedId.value}|${contentOwnerOf(props.mod)}`,
  load,
  join: (old, next) => ({ about: old.about, songs: distinct([...old.songs, ...next.songs]) }),
  size: ({ songs }) => songs.length,
})
watch(() => edits.revisions[props.mod.manifest.id], refresh)

/** 刚改的名字比模组给的新 */
const renamed = ref<Pick<ModPlaylist, 'title' | 'description'> | null>(null)
const about = computed<About>(() => {
  const known = content.value?.about ?? props.opened
  return known.playlist && renamed.value ? { playlist: { ...known.playlist, ...renamed.value } } : known
})
const playlist = computed(() => about.value.playlist ?? null)
const album = computed(() => about.value.album ?? null)
const shown = computed(() => about.value.playlist ?? about.value.album)
const target = computed(() => (about.value.playlist ? targetOfPlaylist(about.value.playlist) : targetOfAlbum(about.value.album)))
const subject = computed(() => (about.value.playlist ? playlistLink(about.value.playlist) : albumLink(about.value.album)))

const search = ref('')
/** 模组能给打开的歌单换顺序、挑掉几首 */
const arranged = useArranged('playlist.load', () => content.value?.songs ?? [], songs => modPlaylistItems({
  source: props.mod.manifest.id, id: album.value ? `album:${openedId.value}` : openedId.value, title: shown.value.title,
}, songs), () => openedId.value)
const tracks = computed(() => [...arranged.value])
const playable = computed(() => playableSongs(tracks.value))
const filtered = computed(() => filterAndRank(search.value, tracks.value, trackSearchTokens))
const totalDuration = computed(() => {
  const minutes = Math.floor(tracks.value.reduce((sum, track) => sum + track.durationMs, 0) / 60_000)
  const hours = Math.floor(minutes / 60)
  return hours ? `${hours}${t('common.hour_short')} ${minutes % 60}${t('common.minute_short')}` : `${minutes}${t('common.minute_short')}`
})
const plays = computed(() => (playlist.value?.playCount
  ? new Intl.NumberFormat(locale.value, { notation: 'compact', maximumFractionDigits: 1 }).format(playlist.value.playCount) : ''))
/** 没翻到底时先用来源说的总数，时长也还不知道 */
const meta = computed(() => [
  album.value?.date ?? '',
  songCountText(t, (hasMore.value ? shown.value.songCount : null) ?? tracks.value.length),
  tracks.value.length && !hasMore.value ? totalDuration.value : '',
].filter(Boolean).join(' · '))
const artists = computed(() => (offers(props.mod, 'artist') ? album.value?.artists ?? [] : []))
const openArtist = ({ id, name }: { id: string, name: string }) =>
  router.push(artistRoute({ modId: props.mod.manifest.id, id, name, coverUrl: '', detail: '' }))

const songList = useTemplateRef<InstanceType<typeof ServerSongList>>('songList')
const canEdit = (method: 'rename' | 'delete' | 'remove') => !!playlist.value && edits.canEdit(playlist.value, method)

const renaming = ref(false)
async function rename(title: string, description: string) {
  if (!playlist.value || !await edits.rename(playlist.value, title, description)) return
  renamed.value = { title, description }
  renaming.value = false
}

const removing = ref<TrackInfo[]>([])
const deleting = ref(false)
const working = ref(false)
async function finish(work: Promise<boolean>): Promise<boolean> {
  working.value = true
  const done = await work
  working.value = false
  return done
}
async function removeSongs() {
  if (!playlist.value || !await finish(edits.remove(playlist.value, removing.value))) return
  removing.value = []
  songList.value?.leaveSelectionMode()
}
async function erase() {
  if (!playlist.value || !await finish(edits.erase(playlist.value))) return
  deleting.value = false
  router.back()
}
</script>

<template>
  <ModDetailFrame
    v-model:search="search"
    :title="shown.title"
    :cover-url="shown.coverUrl"
    :icon="playlist ? 'queue_music' : 'album'"
    :searchable="tracks.length > 0"
    :place="playlist ? 'playlist' : 'album'"
    :subject="subject"
    :current-key="filtered.find(track => track.id === player.currentTrack?.id)?.id ?? null"
    :selecting="songList?.selectionMode ?? false"
    :ensure-rendered="key => songList?.ensureRendered(key) ?? false"
  >
    <template #about>
      <p v-if="artists.length" class="hero-creator">
        <template v-for="(artist, index) in artists" :key="artist.id">
          <span v-if="index"> / </span><button type="button" class="mod-artist-link" @click="openArtist(artist)">{{ artist.name }}</button>
        </template>
      </p>
      <p v-else-if="playlist?.creator || album?.artist" class="hero-creator">{{ playlist?.creator || album?.artist }}</p>
      <p v-if="meta || plays || album?.badges.length" class="hero-meta">
        {{ meta }}<span v-if="plays" class="mod-plays"><span class="material-symbols-rounded">headphones</span>{{ plays }}</span>
        <ModBadges v-if="album?.badges.length" :badges="album.badges" />
      </p>
      <ExpandableText v-if="shown.description" class="hero-desc" :text="shown.description" :lines="2" />
    </template>
    <template #actions>
      <button type="button" class="play-all-btn" :disabled="!playable.length" @click="player.playAll(playable)">
        <span class="material-symbols-rounded filled">play_arrow</span>{{ t('player.play_all') }}
      </button>
      <ModSaveButton :target="target" :own="playlist?.editable" />
      <button type="button" class="hero-icon-btn" :disabled="!playable.length" :title="t('player.shuffle_play')" :aria-label="t('player.shuffle_play')" @click="player.shufflePlay(playable)">
        <span class="material-symbols-rounded">shuffle</span>
      </button>
      <button type="button" class="hero-icon-btn" :disabled="!filtered.length" :title="t('common.multi_select')" :aria-label="t('common.multi_select')" @click="songList?.enterSelectionMode()">
        <span class="material-symbols-rounded">checklist</span>
      </button>
      <ModShareButton v-if="offers(mod, 'link')" :target="target" />
      <button v-if="canEdit('rename')" type="button" class="hero-icon-btn" :title="t('library.rename_playlist')" :aria-label="t('library.rename_playlist')" @click="renaming = true">
        <span class="material-symbols-rounded">edit</span>
      </button>
      <button v-if="canEdit('delete')" type="button" class="hero-icon-btn" :title="t('library.delete_playlist')" :aria-label="t('library.delete_playlist')" @click="deleting = true">
        <span class="material-symbols-rounded">delete</span>
      </button>
      <button type="button" class="hero-icon-btn" :disabled="loading" :title="t('server.refresh')" :aria-label="t('server.refresh')" @click="refresh">
        <span class="material-symbols-rounded" :class="{ spinning: loading }">{{ loading ? 'progress_activity' : 'refresh' }}</span>
      </button>
    </template>

    <div v-if="tracks.length && !filtered.length" class="state-center"><p>{{ t('player.no_results') }}</p></div>
    <ServerSongList
      v-else-if="tracks.length"
      ref="songList"
      :tracks="filtered"
      :queue="tracks"
      :reset-key="`${openedId}:${search}`"
      :hide-album="!!album"
      :removable="canEdit('remove')"
      @remove="removing = $event"
    />
    <ModListFooter
      :loading="loading"
      :error="error"
      :has-more="hasMore"
      :has-content="tracks.length > 0"
      :empty="t('player.empty_playlist')"
      @more="more"
      @retry="retry"
    />

    <template v-if="playlist">
      <ModPlaylistDialog v-model:open="renaming" :heading="t('library.rename_playlist')" :title="playlist.title" :about="playlist.description" @save="rename" />
      <M3Dialog
        :open="removing.length > 0"
        icon="playlist_remove"
        :title="t('mods.removal_playlist', [playlist.title, removing.length])"
        :confirm-text="t('mods.removal_confirm')"
        :busy="working"
        confirm-danger
        @update:open="removing = []"
        @confirm="removeSongs"
      >
        <p class="mod-note">{{ t('mods.playlist_remove_note') }}</p>
      </M3Dialog>
      <M3Dialog
        v-model:open="deleting"
        icon="delete"
        :title="t('mods.playlist_delete', [playlist.title])"
        :confirm-text="t('common.delete')"
        :busy="working"
        confirm-danger
        @confirm="erase"
      >
        <p class="mod-note">{{ t('mods.playlist_remove_note') }}</p>
      </M3Dialog>
    </template>
  </ModDetailFrame>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.mod-artist-link {
  padding: 0;
  color: inherit;
  font: inherit;

  &:hover { text-decoration: underline; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; border-radius: 4px; }
}

.mod-plays {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  margin-left: 10px;
  vertical-align: bottom;

  .material-symbols-rounded { font-size: 15px; }
}

.mod-note { margin: 0; color: var(--md-on-surface-variant); font-size: var(--fs-14); }
.play-all-btn:disabled, .hero-icon-btn:disabled { opacity: 0.45; box-shadow: none; cursor: default; }
</style>
