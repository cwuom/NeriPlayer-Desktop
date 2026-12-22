<script setup lang="ts">
// 货架上的一张歌单：封面是唱片封套，悬停或聚焦时黑胶从右边滑出一截；歌手用圆形头像，没有唱片
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'

defineProps<{
  name: string
  coverUrl?: string
  meta?: string
  /** 圆形头像（歌手） */
  round?: boolean
}>()
</script>

<template>
  <button type="button" class="home-card" data-rove :title="name">
    <span class="card-art" :class="{ round }">
      <span v-if="!round" class="card-disc" aria-hidden="true" />
      <span class="card-cover">
        <span class="material-symbols-rounded" aria-hidden="true">{{ round ? 'person' : 'queue_music' }}</span>
        <BilibiliCoverImage v-if="coverUrl" :src="coverUrl" loading="lazy" />
      </span>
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
  border-radius: var(--radius-cover);

  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 3px; }

  &:hover .card-disc,
  &:focus-visible .card-disc { transform: translateX(12px) rotate(40deg); }
  &:hover .card-name { color: var(--md-primary); }
  &:active .card-disc { transform: translateX(8px) rotate(24deg); }
}

.card-art {
  position: relative;
  display: block;
  aspect-ratio: 1;
}

/* 静止时完全藏在封套后面 */
.card-disc {
  position: absolute;
  inset: 3%;
  border-radius: 50%;
  background:
    radial-gradient(circle, var(--md-primary) 0 15%, #111 15.5% 17%, transparent 17.5%),
    repeating-radial-gradient(circle, #1b1b1d 0 2px, #29292c 2px 3px);
  box-shadow: 0 0 0 0.5px rgb(255 255 255 / 0.14);
  transition: transform 320ms var(--ease-emphasized);
}

.card-cover {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  overflow: hidden;
  border-radius: var(--radius-cover);
  background: var(--md-surface-container-highest);

  .material-symbols-rounded { font-size: 30px; color: var(--md-on-surface-variant); opacity: 0.5; }
  :deep(img) { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }

  &::after {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: inherit;
    box-shadow: inset 0 0 0 1px var(--hairline);
  }

  .round & { border-radius: 50%; }
}

.card-name {
  display: -webkit-box;
  margin-top: 8px;
  overflow: hidden;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  font-size: var(--fs-13);
  line-height: 1.4;
  color: var(--md-on-surface);
  transition: color var(--duration-short);

  .round + & { text-align: center; }
}

.card-meta {
  margin-top: 2px;
  overflow: hidden;
  font-size: var(--fs-12);
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--md-on-surface-variant);
}

@media (prefers-reduced-motion: reduce) {
  .card-disc { transition: none; }
}
</style>
