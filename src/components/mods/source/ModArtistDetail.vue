<script setup lang="ts">
// 模组音源的歌手：头像和简介，下面是热门歌曲、专辑这些标签
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ExpandableText from '@/components/ui/ExpandableText.vue'
import { artistLink, countItems, joinItems, targetOfArtist, typeOfKind, type ModArtist, type ModArtistPage, type ModItems } from '@/modules/mods/source/collections'
import { contentOwnerOf, offers } from '@/modules/mods/source/offers'
import { playableSongs } from '@/modules/mods/source/playable'
import type { InstalledMod } from '@/modules/mods/types'
import { artistItems, artistPage } from '@/stores/mods/catalog'
import { usePlayerStore } from '@/stores/player'
import ModArtistWorks from './ModArtistWorks.vue'
import ModDetailFrame from './ModDetailFrame.vue'
import ModListFooter from './ModListFooter.vue'
import ModPagedItems from './ModPagedItems.vue'
import ModSaveButton from './ModSaveButton.vue'
import ModShareButton from './ModShareButton.vue'
import { kindLook } from './modCards'
import { usePagedContent } from './usePagedContent'

const props = defineProps<{ mod: InstalledMod, opened: ModArtist }>()
const { t } = useI18n()
const player = usePlayerStore()
const owner = computed(() => contentOwnerOf(props.mod))

const { value: page, loading, error, retry } = usePagedContent<ModArtistPage | null>({
  key: () => `${props.opened.id}|${owner.value}`,
  load: async () => ({ value: await artistPage(props.opened), hasMore: false }),
  join: (_, next) => next,
  size: () => 1,
})
const artist = computed(() => page.value?.artist ?? props.opened)
const target = computed(() => targetOfArtist(artist.value))
const facts = computed(() => [artist.value.detail, ...page.value?.facts ?? []].filter(fact => fact.trim()).join(' · '))

const tabs = computed(() => page.value?.tabs ?? [])
const picked = ref<string | null>(null)
const tab = computed(() => tabs.value.find(({ id }) => id === picked.value) ?? tabs.value[0] ?? null)
/** 播放按钮放的是第一个歌曲标签里的歌，标签还没点开过也先取好，不然按钮一直是灰的 */
const songsTab = computed(() => tabs.value.find(item => typeOfKind(item) === 'songs') ?? null)
const works = usePagedContent<ModItems>({
  key: () => (songsTab.value ? `${props.opened.id}|${songsTab.value.id}|${owner.value}` : null),
  load: number => artistItems(props.opened, songsTab.value!, number),
  join: joinItems, size: countItems,
})
const songs = computed(() => playableSongs(works.value.value?.songs ?? []))
</script>

<template>
  <ModDetailFrame
    :title="artist.name"
    :cover-url="artist.coverUrl || page?.backdropUrl || ''"
    icon="person"
    round
    place="artist"
    :subject="artistLink(artist)"
  >
    <template #about>
      <p v-if="facts" class="hero-meta">{{ facts }}</p>
      <ExpandableText v-if="page?.description" class="hero-desc" :text="page.description" :lines="3" />
    </template>
    <template #actions>
      <template v-if="songsTab">
        <button type="button" class="play-all-btn" :disabled="!songs.length" @click="player.playAll(songs)">
          <span class="material-symbols-rounded filled">play_arrow</span>{{ t('player.play_all') }}
        </button>
        <button type="button" class="hero-icon-btn" :disabled="!songs.length" :title="t('player.shuffle_play')" :aria-label="t('player.shuffle_play')" @click="player.shufflePlay(songs)">
          <span class="material-symbols-rounded">shuffle</span>
        </button>
      </template>
      <ModSaveButton :target="target" />
      <ModShareButton v-if="offers(mod, 'link')" :target="target" />
    </template>

    <div v-if="tabs.length > 1" class="server-bar mod-artist-tabs">
      <button
        v-for="item in tabs"
        :key="item.id"
        type="button"
        class="server-chip"
        :class="{ active: item.id === tab?.id }"
        :aria-pressed="item.id === tab?.id"
        @click="picked = item.id"
      >
        <span class="material-symbols-rounded">{{ kindLook(item).icon }}</span><span>{{ item.title || t(kindLook(item).label) }}</span>
      </button>
    </div>
    <ModPagedItems v-if="tab && tab.id === songsTab?.id" :content="works" :reset-key="tab.id" />
    <KeepAlive>
      <ModArtistWorks v-if="tab && tab.id !== songsTab?.id" :key="`${owner}|${tab.id}`" :artist="opened" :tab="tab" :owner="owner" />
    </KeepAlive>
    <ModListFooter
      v-if="!tab"
      :loading="loading"
      :error="error"
      :has-more="false"
      :has-content="false"
      :empty="t('mods.browse_empty')"
      @retry="retry"
    />
  </ModDetailFrame>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;
@use '../../server/serverPane.scss' as pane;

@include pane.controls;

.mod-artist-tabs { margin-top: 20px; }
.play-all-btn:disabled, .hero-icon-btn:disabled { opacity: 0.45; box-shadow: none; cursor: default; }
</style>
