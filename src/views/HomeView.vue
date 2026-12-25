<script setup lang="ts">
// 首页。模组的页面占着它时，应用自己的那些栏目不会去取内容
import HomeFeed from '@/components/home/HomeFeed.vue'
import ModHomePage from '@/components/mods/places/ModHomePage.vue'
import { useModPlacesStore } from '@/stores/mods/places'

defineOptions({ name: 'HomeView' })

const places = useModPlacesStore()
</script>

<template>
  <ModHomePage
    v-if="places.homeMod && places.homePage"
    :key="places.homeMod.manifest.id"
    :mod-id="places.homeMod.manifest.id"
    :target="places.homePage"
  />
  <HomeFeed v-else />
</template>
