<script setup lang="ts">
// 模组可以换掉的图标。没有模组换它时，画里面写的原来的那个
import { computed } from 'vue'
import { useModLookStore } from '@/stores/mods/look'
import ModIconView from '../ModIconView.vue'

defineOptions({ inheritAttrs: false })
const props = withDefaults(defineProps<{ place: string, selected?: boolean }>(), { selected: false })
const look = useModLookStore()
const icon = computed(() => look.appearance.icons[props.place] ?? null)
</script>

<template>
  <ModIconView v-if="icon" v-bind="$attrs" class="mod-slot-icon" :icon="icon" :selected="selected" />
  <slot v-else />
</template>

<style scoped>
/* 和原来的图标字体一样，大小跟着字号走 */
.mod-slot-icon {
  width: 1em;
  height: 1em;
}
</style>
