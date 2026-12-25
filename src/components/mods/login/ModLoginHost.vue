<script setup lang="ts">
// 登录窗口挂在应用最外层，账号页、详情页和模组自己的页面都能打开它
import { computed } from 'vue'
import { useModManageStore } from '@/stores/mods/manage'
import ModLoginDialog from './ModLoginDialog.vue'

const manage = useModManageStore()
const spec = computed(() => manage.signingIn?.contributions.source?.login ?? null)
</script>

<template>
  <ModLoginDialog
    v-if="manage.signingIn && spec"
    :key="manage.signingIn.manifest.id"
    :mod="manage.signingIn"
    :spec="spec"
    @close="manage.stopSigningIn()"
  />
</template>
