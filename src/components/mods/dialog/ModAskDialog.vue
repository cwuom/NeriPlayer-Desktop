<script setup lang="ts">
// 模组弹出的一个窗口：说明、列表、表单，或者一整页内容块
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import ModButton from '@/components/mods/manage/ModButton.vue'
import PagePictureView from '@/components/mods/page/PagePictureView.vue'
import { providePage } from '@/components/mods/page/scene'
import ModPageBody from '@/components/mods/places/ModPageBody.vue'
import { answerOf, dialogRows, isComplete, isSearchable, needsButton, newForm } from '@/modules/mods/dialog/form'
import type { DeskEntry } from '@/modules/mods/dialog/desk'
import type { ModDialogButton } from '@/modules/mods/dialog/model'
import type { DialogQuestion } from '@/stores/mods/screen/dialogs'
import { leaveDialog } from '@/stores/mods/screen/navigation'
import { OpenedModPage } from '@/stores/mods/screen/pages'
import ModDialogFrame from './ModDialogFrame.vue'
import ModDialogIcon from './ModDialogIcon.vue'
import ModDialogRows from './ModDialogRows.vue'

const props = defineProps<{ entry: DeskEntry<DialogQuestion> }>()
const { t } = useI18n()
const { entry } = props
const { dialog, mod, modName } = entry.content

const form = shallowRef(newForm(dialog))
const query = ref('')
const searchable = isSearchable(dialog)
const rows = computed(() => dialogRows(dialog, query.value))

/** 中间的内容块和单独打开的一页是同一种 */
function openBlocks(): OpenedModPage | null {
  if (!dialog.page) return null
  const page = new OpenedModPage({ modId: entry.modId, target: dialog.page, use: 'dialog' })
  const leave = { modId: entry.modId, close: () => entry.reply(null) }
  leaveDialog.value = leave
  providePage(page)
  // 脚本要求关掉时，它给的结果就是回答
  watch(() => page.state.value.finished, finished => { if (finished) entry.reply(page.state.value.answer) })
  onBeforeUnmount(() => {
    if (leaveDialog.value === leave) leaveDialog.value = null
    page.close()
  })
  return page
}
const page = openBlocks()

const ready = computed(() => isComplete(dialog, form.value) && (!page || page.available.value && page.state.value.ready))
const buttons = computed(() => {
  if (!needsButton(dialog)) return []
  const own = dialog.buttons.map(button => ({ button: button as ModDialogButton | null, title: button.title, danger: button.danger }))
  return own.length ? own : [{ button: null, title: dialog.confirm || t('common.confirm'), danger: false }]
})

function confirm(button: ModDialogButton | null) {
  if (ready.value) entry.reply(answerOf(dialog, form.value, page?.values() ?? {}, button))
}

/** 回车等于点最前面的那个，会删东西的要用鼠标点 */
function confirmFirst() {
  const [first] = buttons.value
  if (first && !first.danger) confirm(first.button)
}
</script>

<template>
  <ModDialogFrame
    :title="dialog.title"
    :from="t('mods.dialog_from', [modName])"
    :wide="dialog.sheet || !!page"
    @close="entry.reply(null)"
    @confirm="confirmFirst"
  >
    <template #icon><ModDialogIcon v-if="dialog.icon" :icon="dialog.icon" :mod="mod" /></template>
    <template v-if="dialog.image || dialog.message || rows.length || searchable || page" #default>
      <div v-if="dialog.image" class="picture" :class="{ wide: dialog.image.wide }"><PagePictureView :src="dialog.image.url" :alt="dialog.image.description" /></div>
      <p v-if="dialog.message" class="message">{{ dialog.message }}</p>
      <label v-if="searchable" class="search">
        <span class="material-symbols-rounded" aria-hidden="true">search</span>
        <input v-model="query" type="search" :placeholder="t('mods.dialog_search')" :aria-label="t('mods.dialog_search')" @keydown.enter.prevent />
      </label>
      <ModPageBody v-if="page" class="blocks" />
      <ModDialogRows v-if="rows.length" v-model:form="form" :rows="rows" @answer="value => entry.reply(value)" />
      <p v-else-if="query" class="nothing">{{ t('player.no_results') }}</p>
    </template>
    <template #actions>
      <ModButton @click="entry.reply(null)">{{ dialog.cancel || t('common.cancel') }}</ModButton>
      <!-- 主要的那个放在最右边 -->
      <ModButton
        v-for="{ button, title, danger } in [...buttons].reverse()"
        :key="title"
        :strong="!danger && title === buttons[0].title"
        :danger="danger"
        :disabled="!ready"
        @click="confirm(button)"
      >{{ title }}</ModButton>
    </template>
  </ModDialogFrame>
</template>

<style scoped lang="scss">
.message { margin: 0 0 14px; white-space: pre-line; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; }
.message:last-child { margin-bottom: 0; }

.picture { position: relative; width: 148px; height: 148px; margin: 2px auto 14px; border-radius: var(--radius-lg); overflow: hidden; }
.picture.wide { width: 100%; height: 0; padding-top: 50%; }
.blocks + .mod-dialog-rows { margin-top: 14px; }

.search {
  position: sticky;
  top: 0;
  z-index: 2;
  display: flex;
  align-items: center;
  gap: 8px;
  height: 40px;
  margin-bottom: 12px;
  padding: 0 14px;
  border-radius: 20px;
  background: var(--ask-control);

  input { flex: 1; min-width: 0; border: 0; outline: 0; background: none; color: var(--md-on-surface); font-family: inherit; font-size: var(--fs-14); }
  input::-webkit-search-cancel-button { display: none; }
  .material-symbols-rounded { font-size: 20px; }
  &:focus-within { box-shadow: 0 0 0 2px color-mix(in srgb, var(--md-primary) 60%, transparent); }
}

.nothing { margin: 24px 0; text-align: center; }
</style>
