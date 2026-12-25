<script setup lang="ts">
// 模组自己的一个页面：/mod/:modId/page/:page，参数在 history.state.params 里
import { shallowRef, watch } from 'vue'
import { useRoute } from 'vue-router'
import ModScreenPage from '@/components/mods/places/ModScreenPage.vue'
import { pageTarget } from '@/modules/mods/page/reader'
import { fieldsOf } from '@/modules/mods/read'

const route = useRoute()
const { path } = route

function visitNow() {
  const { position, params } = fieldsOf(history.state)
  return {
    visit: `${String(position ?? '')}:${route.fullPath}`, modId: String(route.params.modId),
    target: pageTarget(String(route.params.page), fieldsOf(params)),
  }
}
const opened = shallowRef(visitNow())
// 同一页换了参数时地址的路径没有变，这个组件会留着用；离开时路径变了，正在淡出的内容不能跟着变
watch(() => route.fullPath, () => { if (route.path === path) opened.value = visitNow() })
</script>

<template>
  <ModScreenPage :key="opened.visit" v-bind="opened" />
</template>
