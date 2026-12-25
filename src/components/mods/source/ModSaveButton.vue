<script setup lang="ts">
// 收藏歌单和专辑、关注歌手，和内置平台的一样收进应用的收藏
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { useArtistFavorite } from '@/modules/library/favoriteArtistState'
import type { ModTarget } from '@/modules/mods/source/collections'
import { modFavoriteInput } from '@/modules/mods/source/favorites'
import { tellSaved } from '@/stores/mods/saves'
import { useToastStore } from '@/stores/toast'

const props = defineProps<{
  target: ModTarget
  /** 用户自己的歌单只收进应用，不用告诉平台 */
  own?: boolean
}>()
const { t } = useI18n()
const toast = useToastStore()
const { following: saved, changing, toggle } = useArtistFavorite(computed(() => modFavoriteInput(props.target)))
const artist = computed(() => props.target.kind === 'artist')
const label = computed(() => {
  if (artist.value) return t(saved.value ? 'player.artist_unsubscribe' : 'player.artist_subscribe')
  return t(saved.value ? 'library.unfavorite_playlist' : 'mods.favorite_add')
})

async function press() {
  const target = props.target
  try {
    await toggle()
  } catch (error) {
    toast.error(String(error))
    return
  }
  if (!artist.value) toast.success(t(saved.value ? 'library.favorite_added' : 'library.favorite_removed'))
  if (!props.own) void tellSaved(target, saved.value)
}
</script>

<template>
  <button
    type="button"
    :class="[artist ? 'mod-follow' : 'mod-save', { active: saved }]"
    :disabled="changing || !target.title"
    :title="label"
    :aria-label="label"
    :aria-pressed="saved"
    @click="press"
  >
    <template v-if="artist"><span class="material-symbols-rounded">{{ saved ? 'check' : 'person_add' }}</span>{{ label }}</template>
    <span v-else class="material-symbols-rounded" :class="{ filled: saved }">favorite</span>
  </button>
</template>

<style scoped lang="scss">
.mod-save, .mod-follow {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 40px;
  border-radius: var(--radius-full);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface);
  transition: background var(--duration-short), color var(--duration-short), transform var(--duration-short);

  .material-symbols-rounded { font-size: 21px; }
  &:hover { background: color-mix(in srgb, var(--md-on-surface) 8%, var(--md-surface-container-high)); }
  &:active { transform: scale(0.94); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
  &:disabled { opacity: 0.45; }
  &.active { background: color-mix(in srgb, var(--md-primary) 14%, var(--md-surface-container-high)); color: var(--md-primary); }
}

.mod-save { width: 40px; }

.mod-follow {
  gap: 6px;
  padding: 0 18px 0 14px;
  font-size: var(--fs-14);
  font-weight: 600;
}
</style>
