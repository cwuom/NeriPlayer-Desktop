<script setup lang="ts">
import { onExpandAfterEnter, onExpandAfterLeave, onExpandEnter, onExpandLeave } from '../settingsShared'

// 开关打开后才出现的下级设置：高度展开、收起时一起淡入淡出。
// 外层类名 .setting-rows 让 settingsPrimitives 把里面的行并进同一个圆角容器
defineProps<{ show: boolean }>()
</script>

<template>
  <Transition @enter="onExpandEnter" @after-enter="onExpandAfterEnter" @leave="onExpandLeave" @after-leave="onExpandAfterLeave">
    <div v-if="show" class="setting-rows"><slot /></div>
  </Transition>
</template>
