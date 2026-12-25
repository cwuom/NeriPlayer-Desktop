<script setup lang="ts">
// “添加到歌单”窗口里模组音源的歌单。别处来的歌先在那个音源里找同一首
import { ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Input from '@/components/ui/M3Input.vue'
import { failureText, tellText } from '@/modules/mods/manage/failureText'
import type { ModPlaylist } from '@/modules/mods/source/collections'
import { sourceNameOf } from '@/modules/mods/source/offers'
import type { InstalledMod } from '@/modules/mods/types'
import { canCreatePlaylist, useModPlaylistsStore } from '@/stores/mods/playlists'
import type { TrackInfo } from '@/types/track'
import { songCountText } from './modCards'

const props = defineProps<{ tracks: TrackInfo[] }>()
const emit = defineEmits<{ done: [] }>()
const { t } = useI18n()
const edits = useModPlaylistsStore()
const MAX_TITLE = 200

const opened = ref<string | null>(null)
const playlists = ref<ModPlaylist[]>([])
const loading = ref(false)
const problem = ref('')
const busy = ref(false)
const name = ref('')

let turn = 0
watch(opened, async (modId) => {
  const mine = ++turn
  playlists.value = []
  problem.value = ''
  name.value = ''
  loading.value = !!modId
  if (!modId) return
  try {
    const found = await edits.open(modId)
    if (mine === turn) playlists.value = found
  } catch (error) {
    if (mine === turn) problem.value = tellText(t, failureText(error, 'mods.browse_failed'))
  } finally {
    if (mine === turn) loading.value = false
  }
})

async function submit(work: () => Promise<boolean>) {
  if (busy.value || !props.tracks.length) return
  busy.value = true
  const done = await work()
  busy.value = false
  if (done) emit('done')
}
const add = (playlist: ModPlaylist) => submit(() => edits.add(playlist, props.tracks))
const create = (mod: InstalledMod) => { if (name.value.trim()) void submit(() => edits.addToNew(mod.manifest.id, name.value.trim(), props.tracks)) }
</script>

<template>
  <div v-for="mod in edits.targets()" :key="mod.manifest.id" class="mod-target">
    <button type="button" class="mod-target-row" :aria-expanded="opened === mod.manifest.id" @click="opened = opened === mod.manifest.id ? null : mod.manifest.id">
      <span class="mod-target-icon"><span class="material-symbols-rounded">extension</span></span>
      <span class="mod-target-name">{{ t('mods.playlist_add', [sourceNameOf(mod)]) }}</span>
      <span class="material-symbols-rounded mod-target-arrow" :class="{ open: opened === mod.manifest.id }">expand_more</span>
    </button>
    <div v-if="opened === mod.manifest.id" class="mod-target-list" :class="{ busy }">
      <div v-if="canCreatePlaylist(mod)" class="mod-target-create">
        <M3Input v-model="name" :placeholder="t('library.playlist_name_placeholder')" :maxlength="MAX_TITLE" @enter="create(mod)" />
        <button type="button" :disabled="!name.trim() || busy" :title="t('library.create_playlist')" :aria-label="t('library.create_playlist')" @click="create(mod)">
          <span class="material-symbols-rounded">add</span>
        </button>
      </div>
      <button v-for="playlist in playlists" :key="playlist.id" type="button" class="mod-target-item" :disabled="busy" @click="add(playlist)">
        <span class="mod-target-name">{{ playlist.title }}</span>
        <span class="mod-target-count">{{ songCountText(t, playlist.songCount) }}</span>
      </button>
      <p v-if="loading || busy" class="mod-target-note" role="status"><span class="material-symbols-rounded server-spin">progress_activity</span></p>
      <p v-else-if="problem" class="mod-target-note" role="status">{{ problem }}</p>
      <p v-else-if="!playlists.length" class="mod-target-note">{{ t('library.playlist_empty_title') }}</p>
    </div>
  </div>
</template>

<style scoped lang="scss">
@use '../../server/serverPane.scss' as pane;

@include pane.states;

.mod-target { flex-shrink: 0; margin-bottom: 4px; }

.mod-target-row, .mod-target-item {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  padding: 10px 12px;
  border-radius: var(--radius-md);
  color: var(--md-on-surface);
  text-align: left;
  transition: background 150ms;

  &:hover { background: var(--md-surface-container); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.mod-target-icon {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 40px;
  height: 40px;
  border-radius: var(--radius-md);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface-variant);
}

.mod-target-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  font-size: var(--fs-14);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.mod-target-arrow {
  color: var(--md-on-surface-variant);
  font-size: 20px;
  transition: transform 200ms var(--ease-standard, ease);

  &.open { transform: rotate(180deg); }
}

.mod-target-list {
  max-height: 32vh;
  overflow-y: auto;
  padding: 2px 0 6px 52px;

  &.busy { opacity: 0.7; }
}

.mod-target-create {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 12px 4px 0;

  > :first-child { flex: 1; min-width: 0; }

  > button {
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    border-radius: var(--radius-full);
    color: var(--md-primary);

    &:hover { background: var(--state-hover); }
    &:disabled { opacity: 0.4; }
  }
}

.mod-target-count { flex-shrink: 0; color: var(--md-on-surface-variant); font-size: var(--fs-13); }
.mod-target-note { margin: 0; padding: 10px 12px; color: var(--md-on-surface-variant); font-size: var(--fs-13); }
</style>
