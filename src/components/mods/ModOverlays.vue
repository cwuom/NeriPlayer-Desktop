<script setup lang="ts">
// 盖在整个窗口上的：模组的弹窗、提示条、进度和权限询问
import { onBeforeUnmount } from 'vue'
import { useRouter, type RouteLocationRaw } from 'vue-router'
import type { ModPageTarget } from '@/modules/mods/types'
import { modConsents, modDialogs, modProgresses } from '@/stores/mods/screen/dialogs'
import { modNavigation, type PlayerPage } from '@/stores/mods/screen/navigation'
import { modSnackbar } from '@/stores/mods/screen/notices'
import { openModActions } from '@/stores/mods/screen/actions'
import { closeKeptPages } from '@/stores/mods/screen/pages'
import ModHaltNotice from './ModHaltNotice.vue'
import ModQuestionDialog from './app/ModQuestionDialog.vue'
import ModAskDialog from './dialog/ModAskDialog.vue'
import ModConsentDialog from './dialog/ModConsentDialog.vue'
import ModProgressDialog from './dialog/ModProgressDialog.vue'
import ModSnackbarCard from './dialog/ModSnackbarCard.vue'
import ModLoginHost from './login/ModLoginHost.vue'

/** 播放页归主窗口管 */
const emit = defineEmits<{ showPlayer: [page: PlayerPage], leavePlayer: [] }>()
const router = useRouter()
const { open: dialogs } = modDialogs
const { open: consents } = modConsents

/** 历史记录里只能放普通的数据 */
const plain = <T,>(value: T): T => JSON.parse(JSON.stringify(value)) as T

/** 地址里带上参数的短码，同一页换了参数才算另一个地址 */
function markOf(params: object): string {
  let mark = 7
  for (const letter of JSON.stringify(params)) mark = (mark * 31 + (letter.codePointAt(0) ?? 0)) >>> 0
  return mark.toString(36)
}

function locationOf(modId: string, { page, params, playlist, album, artist }: ModPageTarget): RouteLocationRaw {
  for (const [kind, subject] of Object.entries({ playlist, album, artist })) {
    if (subject) return { name: 'mod-collection', params: { modId, kind, id: String(subject.id) }, state: { subject: plain(subject) } as never }
  }
  const query = Object.keys(params).length ? { with: markOf(params) } : undefined
  return { name: 'mod-page', params: { modId, page }, query, state: { params: plain(params) } as never }
}

function go(location: RouteLocationRaw) {
  emit('leavePlayer')
  void router.push(location)
}

modNavigation.value = {
  openPage: (modId, target) => go(locationOf(modId, target)),
  showPlayer: page => emit('showPlayer', page),
  openModSettings: modId => go({ name: 'settings', query: { section: 'mods', mod: modId } }),
}
openModActions()
onBeforeUnmount(() => {
  modNavigation.value = null
  closeKeptPages()
})
</script>

<template>
  <Teleport to="body">
    <Transition name="mod-snack" mode="out-in">
      <ModSnackbarCard v-if="modSnackbar" :key="modSnackbar.id" :open="modSnackbar" />
    </Transition>
    <TransitionGroup name="mod-ask">
      <ModProgressDialog v-for="open in modProgresses" :key="`progress:${open.handle}`" :open="open" :step="open.step" />
      <ModAskDialog v-for="entry in dialogs" :key="`ask:${entry.id}`" :entry="entry" />
      <ModConsentDialog v-for="entry in consents" :key="`consent:${entry.id}`" :entry="entry" />
    </TransitionGroup>
  </Teleport>
  <ModQuestionDialog />
  <ModLoginHost />
  <ModHaltNotice />
</template>
