<script setup lang="ts">
// 模组放在应用页面里的卡片。place 还可以是 playlist.top、album.top、artist.top，这时 subject 是正在看的那一个
import { computed } from 'vue'
import { subjectOf, targetAbout } from '@/modules/mods/places/bars'
import { useModPlacesStore } from '@/stores/mods/places'
import ModPlaceCard from './ModPlaceCard.vue'

const props = defineProps<{ place: string, subject?: unknown }>()
const places = useModPlacesStore()
/** 换了一个歌单，或者模组换了参数，就是另一张卡片 */
const cards = computed(() => places.cards(props.place).map((card) => {
  const target = targetAbout(card.page, subjectOf(props.place, props.subject))
  return { card, target, key: `${card.modId}/${card.id}/${JSON.stringify(target)}` }
}))
</script>

<template>
  <div v-if="cards.length" class="mod-place-cards">
    <ModPlaceCard v-for="{ card, target, key } in cards" :key="key" :card="card" :target="target" />
  </div>
</template>

<style scoped>
.mod-place-cards { display: grid; gap: 16px; }
.mod-place-cards:empty { display: none; }
</style>
