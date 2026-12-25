<script setup lang="ts">
// 一页最上面的大横幅：背景、封面、标题和几个按钮
import { computed } from 'vue'
import ExpandableText from '@/components/ui/ExpandableText.vue'
import type { HeroBlock } from '@/modules/mods/page/model'
import PageButtonView from './PageButtonView.vue'
import PagePictureView from './PagePictureView.vue'

const props = defineProps<{ block: HeroBlock }>()
const picture = computed(() => props.block.backdrop ?? props.block.cover)
</script>

<template>
  <section class="page-hero">
    <div class="banner" :class="{ tall: picture }">
      <div class="ground" aria-hidden="true">
        <div v-if="picture" class="backdrop" :class="{ blurred: !block.backdrop }"><PagePictureView :src="picture" /></div>
      </div>
      <div class="front">
        <span v-if="block.cover || block.icon" class="cover" :class="block.shape"><PagePictureView :src="block.cover" :icon="block.icon" :icon-size="44" /></span>
        <div class="words">
          <h2 class="title">{{ block.title }}</h2>
          <p v-if="block.detail" class="detail">{{ block.detail }}</p>
          <p v-if="block.facts.length" class="facts">{{ block.facts.join(' · ') }}</p>
        </div>
      </div>
    </div>
    <div v-if="block.buttons.length" class="buttons">
      <PageButtonView v-for="(button, index) in block.buttons" :key="index" :button="button" />
    </div>
    <ExpandableText v-if="block.description" class="description" :text="block.description" :lines="3" />
  </section>
</template>

<style scoped lang="scss">
.banner {
  position: relative;
  display: flex;
  align-items: flex-end;
  min-height: 180px;
  border-radius: var(--radius-xl);
  overflow: hidden;
  color: #fff;
}

.tall { min-height: 260px; }
.ground { position: absolute; inset: 0; background: linear-gradient(135deg, var(--md-primary), var(--md-tertiary)); }
.backdrop { position: absolute; inset: 0; }
.blurred { transform: scale(1.2); filter: blur(28px); }

/* 字下面垫一层暗色，什么图片上都看得清 */
.ground::after { content: ''; position: absolute; inset: 0; background: linear-gradient(to top, rgb(0 0 0 / 0.62), rgb(0 0 0 / 0.12) 70%); }

.front { position: relative; display: flex; align-items: flex-end; gap: 18px; min-width: 0; width: 100%; padding: 22px; }
.cover { position: relative; flex-shrink: 0; width: 112px; height: 112px; border-radius: var(--radius-lg); box-shadow: var(--shadow-3); background: rgb(255 255 255 / 0.14); --page-ink-soft: #fff; }
.cover.round { border-radius: 50%; }
.cover.wide { width: 168px; height: 95px; }
.words { min-width: 0; overflow-wrap: anywhere; }
.title { margin: 0; font-size: var(--fs-headline); font-weight: 700; line-height: 1.25; letter-spacing: var(--tracking-title); }
.detail { margin: 5px 0 0; font-size: var(--fs-14); opacity: 0.92; }
.facts { margin: 4px 0 0; font-size: var(--fs-12); opacity: 0.8; }
.buttons { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 14px; }
.description { margin-top: 12px; color: var(--page-ink-soft); }
</style>
