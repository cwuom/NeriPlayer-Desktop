<script setup lang="ts">
// 二维码在本机画，内容不会交给别的网站
import { computed } from 'vue'
import { qrMatrix, qrPath } from '@/modules/mods/manage/qr'

const props = defineProps<{ text: string, label: string, faded: boolean }>()
/** 四周留白，扫码的应用要靠它认出边缘 */
const QUIET = 2

/** 太长画不下时是 null */
const code = computed(() => {
  try {
    const matrix = qrMatrix(props.text)
    return { path: qrPath(matrix), box: `${-QUIET} ${-QUIET} ${matrix.size + QUIET * 2} ${matrix.size + QUIET * 2}` }
  } catch {
    return null
  }
})
</script>

<template>
  <div class="mod-qr" :class="{ faded }">
    <svg v-if="code" :viewBox="code.box" role="img" :aria-label="label" shape-rendering="crispEdges"><path :d="code.path" fill="#000" /></svg>
  </div>
</template>

<style scoped>
.mod-qr {
  width: 208px;
  height: 208px;
  margin: 0 auto;
  overflow: hidden;
  border-radius: var(--radius-md);
  background: #fff;
}

.mod-qr svg { display: block; width: 100%; height: 100%; transition: opacity var(--duration-short); }
.mod-qr.faded svg { opacity: 0.15; }
</style>
