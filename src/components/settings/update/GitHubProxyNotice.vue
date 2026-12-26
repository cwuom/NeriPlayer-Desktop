<script setup lang="ts">
// 开启 GitHub 代理前要让用户知道的事：设置页的开关和更新窗口问的是同一段话
import { I18nT, useI18n } from 'vue-i18n'
import { useGitHubProxyStore } from '@/stores/update/githubProxy'

const { t } = useI18n()
const proxy = useGitHubProxyStore()
</script>

<template>
  <div class="proxy-notice">
    <p>{{ t('update.proxy_use') }}</p>
    <I18nT keypath="update.proxy_third_party" tag="p" scope="global">
      <template #hosts>
        <template v-for="(host, index) in proxy.hosts" :key="host">{{ index ? ', ' : '' }}<span class="host">{{ host }}</span></template>
      </template>
    </I18nT>
    <p>{{ t('update.proxy_signature') }}</p>
  </div>
</template>

<style scoped lang="scss">
.proxy-notice {
  display: flex;
  flex-direction: column;
  gap: 8px;
  white-space: normal;

  p { margin: 0; }
}

/* 域名整段换行，不在连字符处断开 */
.host {
  display: inline-block;
  max-width: 100%;
  overflow-wrap: anywhere;
}
</style>
