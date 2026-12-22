<script setup lang="ts">
// 更多面板的「不喜欢哪位歌手」子视图（对齐 Android DislikeArtistPickerDialog）：逐位勾选，点一次标记、再点一次取消
import { useI18n } from 'vue-i18n'
import type { DislikeArtistChoice } from '@/modules/netease/dislikedArtists'
import GlidePill from '@/components/ui/GlidePill.vue'

defineProps<{
  choices: readonly DislikeArtistChoice[]
  isMarked: (choice: DislikeArtistChoice) => boolean
}>()
const emit = defineEmits<{ back: []; toggle: [choice: DislikeArtistChoice] }>()
const { t } = useI18n()
</script>

<template>
  <div class="np-more-sub-header">
    <button class="np-more-back" :aria-label="t('common.back')" @click="emit('back')">
      <span class="material-symbols-rounded">arrow_back</span>
    </button>
    <h4 id="np-dislike-artists-title" class="np-more-title">{{ t('player.heartbeat_dislike_artist_picker_title') }}</h4>
  </div>
  <p class="np-more-hint">{{ t('player.heartbeat_dislike_artist_picker_desc') }}</p>
  <div class="np-more-menu np-more-group" role="group" aria-labelledby="np-dislike-artists-title">
    <GlidePill selector=".np-more-list-item" />
    <button
      v-for="choice in choices"
      :key="choice.keys[0]"
      type="button"
      class="np-more-list-item"
      role="checkbox"
      :aria-checked="isMarked(choice)"
      @click="emit('toggle', choice)"
    >
      <span class="material-symbols-rounded" :class="{ filled: isMarked(choice) }" aria-hidden="true">person</span>
      <span class="np-more-list-info">
        <span class="np-more-list-headline">{{ choice.name }}</span>
      </span>
      <Transition name="np-more-swap">
        <span v-if="isMarked(choice)" class="material-symbols-rounded np-more-list-check" aria-hidden="true">check</span>
      </Transition>
    </button>
  </div>
</template>
