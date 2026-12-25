<script setup lang="ts">
import { ref } from 'vue'
import { useRouter } from 'vue-router'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import CollectionContextMenu from '@/components/CollectionContextMenu.vue'
import { useRenderWindow } from './useRenderWindow'
import type { ServerCard } from './serverCards'

const props = defineProps<{
  cards: readonly ServerCard[]
  /** 换成另一份列表时改变；同一份列表刷新时保持不变 */
  resetKey?: string
  /** 排成一行，左右滚动 */
  row?: boolean
}>()

const router = useRouter()
const menuRef = ref<InstanceType<typeof CollectionContextMenu> | null>(null)
const { visibleItems, hasMore, sentinel } = useRenderWindow(() => props.cards, () => props.resetKey)
</script>

<template>
  <div class="server-cards">
    <div class="server-grid" :class="{ row }">
      <button
        v-for="card in visibleItems"
        :key="card.key"
        type="button"
        class="server-card"
        :title="card.name"
        @click="router.push(card.route)"
        @contextmenu="menuRef?.open($event, { route: card.route, subject: card.subject })"
      >
        <span class="server-card-cover" :class="{ round: card.round }">
          <BilibiliCoverImage v-if="card.coverUrl" :src="card.coverUrl" loading="lazy">
            <span class="material-symbols-rounded filled">{{ card.icon }}</span>
          </BilibiliCoverImage>
          <span v-else class="material-symbols-rounded filled">{{ card.icon }}</span>
        </span>
        <span class="server-card-name">{{ card.name }}</span>
        <span v-if="card.meta" class="server-card-meta">{{ card.meta }}</span>
      </button>
    </div>
    <div v-if="hasMore" ref="sentinel" class="server-sentinel" aria-hidden="true" />
    <CollectionContextMenu ref="menuRef" />
  </div>
</template>

<style scoped lang="scss">
.server-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(148px, 1fr));
  gap: 20px 16px;
  padding-bottom: 12px;

  &.row {
    display: flex;
    overflow-x: auto;
    /* 卡片的外边距是负的，留出最左边那张悬停和焦点框的位置 */
    margin: -4px;
    padding: 4px 4px 12px;

    > .server-card { flex: 0 0 156px; }
  }
}

.server-card {
  display: flex;
  flex-direction: column;
  min-width: 0;
  /* content-visibility 会裁掉超出边框的部分，留出悬停上移和焦点框的位置；圆角会切到左下角的文字，所以不设 */
  margin: -4px;
  padding: 4px;
  border: 0;
  background: transparent;
  color: var(--md-on-surface);
  font-family: inherit;
  text-align: left;
  cursor: pointer;
  content-visibility: auto;
  contain-intrinsic-size: 148px 196px;

  &:focus-visible { outline: none; }
  &:focus-visible .server-card-cover { outline: 2px solid var(--md-primary); outline-offset: 2px; }
  &:hover .server-card-cover { transform: translateY(-2px); }
}

.server-card-cover {
  display: flex;
  align-items: center;
  justify-content: center;
  aspect-ratio: 1;
  overflow: hidden;
  border-radius: var(--radius-lg);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface-variant);
  box-shadow: inset 0 0 0 1px var(--hairline);
  transition: transform 200ms var(--easing-emphasized, cubic-bezier(0.2, 0, 0, 1));

  &.round { border-radius: 50%; }
  :deep(img) { width: 100%; height: 100%; object-fit: cover; }
  .material-symbols-rounded { font-size: 40px; opacity: 0.45; }
}

.server-card-name,
.server-card-meta {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.server-card-name { margin-top: 9px; font-size: var(--fs-13); font-weight: 600; }
.server-card-meta { margin-top: 2px; font-size: var(--fs-12); color: var(--md-on-surface-variant); }

.server-card-cover.round ~ .server-card-name,
.server-card-cover.round ~ .server-card-meta { text-align: center; }

.server-sentinel { height: 1px; }

@media (prefers-reduced-motion: reduce) {
  .server-card-cover { transition: none; }
}
</style>
