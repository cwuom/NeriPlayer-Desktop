<script setup lang="ts">
// 模组放在应用页面里的卡片。place 还可以是 playlist.top、album.top、artist.top，这时 subject 是正在看的那一个
defineProps<{ place: string, subject?: unknown }>()
</script>

<template>
  <div v-if="false" />
</template>
