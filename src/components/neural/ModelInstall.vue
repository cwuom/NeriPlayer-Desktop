<script setup lang="ts">
// 一组模型的下载状态：一行说明，下载时有进度条，下面是能做的操作。颜色取自外层，深色玻璃和设置页都能用
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { useNeuralModelsStore } from '@/stores/neural/models'
import { installFailureKey, type ModelPackage } from '@/modules/neural/models'
import { formatStorageSize } from '@/utils/storage'
import ExpandReveal from './ExpandReveal.vue'
import NeuralProgress from './NeuralProgress.vue'

const props = defineProps<{
  modelPackage: ModelPackage
  /** 还没下载、也没有出错时的说明 */
  description?: string
  /** 装好以后不显示状态和删除 */
  hideInstalled?: boolean
  // 装好后外层常常马上换掉这个组件，卸载以后事件发不出去，所以用回调
  afterInstall?: () => void
  afterRemove?: () => void
}>()

const { t } = useI18n()
const models = useNeuralModelsStore()
const install = computed(() => models.installOf(props.modelPackage))
const info = computed(() => models.modelOf(props.modelPackage))
const size = computed(() => formatStorageSize(info.value?.sizeBytes ?? 0))
/** 没有运行库时装了也用不了，只留下删除 */
const usable = computed(() => models.support?.available ?? false)
const hasLeftovers = computed(() => models.hasLeftovers(props.modelPackage))

const text = computed(() => {
  const state = install.value
  switch (state.phase) {
    case 'importing': return t('neural_model.importing')
    case 'failed': return t(installFailureKey(state.reason))
    case 'downloading': return state.totalBytes > 0
      ? t('neural_model.downloading', { done: formatStorageSize(state.doneBytes), total: formatStorageSize(state.totalBytes) })
      : t('neural_model.connecting')
    default: return info.value?.installed
      ? (props.hideInstalled ? '' : t('neural_model.installed', { size: size.value }))
      : props.description ?? ''
  }
})
/** null 不显示进度条，负数表示还不知道进度 */
const progress = computed(() => {
  const state = install.value
  if (state.phase === 'importing') return -1
  if (state.phase !== 'downloading') return null
  return state.totalBytes > 0 ? state.doneBytes / state.totalBytes : -1
})

async function finish(work: Promise<boolean>, done: (() => void) | undefined) {
  if (await work) done?.()
}

function download() {
  void finish(models.install(props.modelPackage), props.afterInstall)
}

function importFiles() {
  void finish(models.importFrom(props.modelPackage, t('neural_model.import_title')), props.afterInstall)
}

function remove() {
  void finish(models.remove(props.modelPackage), props.afterRemove)
}
</script>

<template>
  <div class="model-install">
    <p v-if="text" class="model-install-text" :class="{ failed: install.phase === 'failed' }" aria-live="polite">{{ text }}</p>
    <ExpandReveal :show="progress !== null">
      <NeuralProgress class="model-install-progress" :value="progress ?? 1" />
    </ExpandReveal>
    <div class="model-install-actions">
      <button v-if="install.phase === 'downloading'" type="button" class="neural-action" @click="models.cancel(modelPackage)">{{ t('common.cancel') }}</button>
      <template v-else-if="install.phase !== 'importing'">
        <button v-if="info?.installed && !hideInstalled" type="button" class="neural-action" @click="remove">{{ t('neural_model.delete') }}</button>
        <template v-else-if="!info?.installed">
          <template v-if="usable">
            <button type="button" class="neural-action neural-action--primary" @click="download">
              {{ install.phase === 'failed' ? t('neural_model.retry') : t('neural_model.download', { size }) }}
            </button>
            <button type="button" class="neural-action" @click="importFiles">{{ t('neural_model.import') }}</button>
          </template>
          <button v-if="hasLeftovers" type="button" class="neural-action" @click="remove">{{ t('neural_model.delete_partial') }}</button>
        </template>
      </template>
    </div>
  </div>
</template>

<style scoped lang="scss">
@use './neural';

.model-install { display: flex; flex-direction: column; }
.model-install-progress { margin-top: 8px; }

.model-install-text {
  margin: 0;
  color: var(--neural-dim, var(--md-on-surface-variant));
  font-size: var(--fs-12);
  line-height: 1.5;

  &.failed { color: var(--neural-error, var(--md-error)); }
}

.model-install-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;

  &:not(:first-child) { margin-top: 8px; }
  &:empty { display: none; }
}
</style>
