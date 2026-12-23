<script setup lang="ts">
// 展开、收起时高度和透明度一起过渡。间距要写在插槽内容里，收起时才能一起收掉
import { onExpandAfterEnter, onExpandAfterLeave, onExpandEnter, onExpandLeave } from '@/components/settings/settingsShared'

defineProps<{ show: boolean }>()
</script>

<template>
  <Transition @enter="onExpandEnter" @after-enter="onExpandAfterEnter" @leave="onExpandLeave" @after-leave="onExpandAfterLeave">
    <div v-if="show"><slot /></div>
  </Transition>
</template>
