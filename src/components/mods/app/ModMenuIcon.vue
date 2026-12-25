<script setup lang="ts">
// 菜单里一项的图标：模组自己画了就用它的，其他的照旧是图标字体里的名字
import { computed } from 'vue'
import ModIconView from '@/components/mods/ModIconView.vue'
import { modMenuIcon, type MenuSubject } from '@/stores/mods/app/menu'
import type { ContextMenuActionItem } from '@/utils/contextMenu'

const props = defineProps<{ item: ContextMenuActionItem, subject: MenuSubject | null }>()
const icon = computed(() => modMenuIcon(props.item.id, props.subject))
</script>

<template>
  <ModIconView v-if="icon" :icon="icon" :size="19" />
  <template v-else>{{ item.icon }}</template>
</template>
