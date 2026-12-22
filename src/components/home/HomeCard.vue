<script setup lang="ts">
// 货架上的一张歌单；歌手用圆形头像。点开时封面会飞进详情页，所以把封面元素一起交出去
import { ref } from 'vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'

defineProps<{
  name: string
  coverUrl?: string
  meta?: string
  /** 圆形头像（歌手） */
  round?: boolean
}>()
const emit = defineEmits<{ open: [cover: HTMLElement | null] }>()
const coverRef = ref<HTMLElement | null>(null)
</script>

<template>
  <button type="button" class="home-card" :class="{ round }" data-rove :title="name" @click="emit('open', coverRef)">
    <span ref="coverRef" class="card-cover">
      <span class="material-symbols-rounded" aria-hidden="true">{{ round ? 'person' : 'queue_music' }}</span>
      <BilibiliCoverImage v-if="coverUrl" :src="coverUrl" loading="lazy" />
    </span>
    <span class="card-name">{{ name }}</span>
    <span v-if="meta" class="card-meta">{{ meta }}</span>
  </button>
</template>

<style scoped lang="scss">
.home-card {
  display: flex;
  flex-direction: column;
  align-self: start;
  min-width: 0;
  text-align: left;
  border-radius: 16px;

  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 4px; }
  &:hover .card-cover {
    transform: translateY(-5px);
    box-shadow: 0 16px 34px rgb(0 0 0 / 0.2), 0 3px 8px rgb(0 0 0 / 0.1);
    :deep(img) { transform: scale(1.05); }
  }
  &:active .card-cover { transform: translateY(-1px) scale(0.98); }
}

.card-cover {
  position: relative;
  display: grid;
  place-items: center;
  aspect-ratio: 1;
  overflow: hidden;
  border-radius: 16px;
  background: var(--md-surface-container-highest);
  box-shadow: 0 2px 8px rgb(0 0 0 / 0.08);
  transition: transform 420ms var(--spring-pop), box-shadow 280ms ease-out;

  .material-symbols-rounded { font-size: 34px; color: var(--md-on-surface-variant); opacity: 0.45; }
  :deep(img) {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    transition: transform 600ms var(--spring-soft);
  }
  .round & { border-radius: 50%; }
}

.card-name {
  display: -webkit-box;
  margin-top: 12px;
  overflow: hidden;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  font-size: var(--fs-13);
  font-weight: 600;
  line-height: 1.4;
  color: var(--md-on-surface);
}

.card-meta {
  margin-top: 2px;
  overflow: hidden;
  font-size: var(--fs-12);
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--md-on-surface-variant);
}

.round { .card-name, .card-meta { text-align: center; } }
</style>
