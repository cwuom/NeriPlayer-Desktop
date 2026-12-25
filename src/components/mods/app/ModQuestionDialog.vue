<script setup lang="ts">
// 模组要删东西、下载或者改平台账号时，应用自己问用户的窗口。主窗口里放一个就够
import { onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { answerModQuestion, askedQuestion } from '@/stores/mods/app/questions'

/** 窗口可能正好出现在用户要点的地方，头一小会儿不收「同意」 */
const READY_AFTER_MS = 500

const { t } = useI18n()
const ready = ref(false)
let timer: ReturnType<typeof setTimeout> | undefined

watch(() => askedQuestion.value?.key, (key) => {
  clearTimeout(timer)
  ready.value = false
  if (key !== undefined) timer = setTimeout(() => { ready.value = true }, READY_AFTER_MS)
}, { immediate: true })
onBeforeUnmount(() => clearTimeout(timer))
</script>

<template>
  <M3Dialog
    :open="!!askedQuestion"
    :title="askedQuestion?.title"
    :confirm-text="askedQuestion?.confirm"
    :confirm-disabled="!ready"
    @confirm="answerModQuestion(true)"
    @cancel="answerModQuestion(false)"
  >
    <template v-if="askedQuestion">
      <p class="mod-question-seal">
        <span class="material-symbols-rounded" aria-hidden="true">verified_user</span>
        <span>{{ t('mods.consent_by_app') }}</span>
      </p>
      <p class="mod-question-from">{{ t('mods.question_from', [askedQuestion.modName]) }}</p>
      <p class="mod-question-message">{{ askedQuestion.message }}</p>
    </template>
  </M3Dialog>
</template>

<style scoped lang="scss">
.mod-question-seal {
  display: flex;
  align-items: center;
  margin: 0 0 10px;
  color: var(--md-primary);
  font-size: 13px;
  font-weight: 600;

  .material-symbols-rounded {
    margin-right: 6px;
    font-size: 18px;
  }
}

.mod-question-from {
  margin: 0 0 10px;
  color: var(--md-on-surface);
}

.mod-question-message {
  max-height: 40vh;
  margin: 0;
  overflow-y: auto;
  overflow-wrap: anywhere;
  white-space: pre-line;
}
</style>
