<script setup lang="ts">
// 歌单、专辑、歌手卡片的通用右键菜单：打开、复制网页链接、在浏览器中打开；远端歌单另有收藏 / 取消收藏
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import { openExternalUrl } from '@/modules/links/openExternalUrl'
import ModContextMenu from '@/components/mods/app/ModContextMenu.vue'
import { collectionSubject } from '@/stores/mods/app/menu'
import { useToastStore } from '@/stores/toast'
import type { CollectionMenuTarget } from '@/utils/collectionLinks'
import { createContextMenuItem, type ContextMenuActionItem } from '@/utils/contextMenu'
import { writeClipboardText } from '@/utils/clipboard'
import { createLogger } from '@/utils/logger'
import {
  isPlaylistFavorite,
  setPlaylistFavorite,
  type PlaylistFavoriteTarget,
} from '@/modules/library/playlistFavorite'

const { t } = useI18n()
const router = useRouter()
const toast = useToastStore()
const log = createLogger('collection-context-menu')

const menu = ref<{ open: boolean; x: number; y: number; target: CollectionMenuTarget | null }>({
  open: false, x: 0, y: 0, target: null,
})
// 收藏状态要查一次才知道；查询期间该项不可点，菜单换了目标后旧结果丢弃
const favorite = ref<{ target: PlaylistFavoriteTarget; saved: boolean | null } | null>(null)
let favoriteRequest = 0

const subject = computed(() => collectionSubject(menu.value.target?.subject, favorite.value?.target))

const items = computed(() => {
  const webUrl = menu.value.target?.webUrl
  return [
    createContextMenuItem(t('common.open'), { id: 'open', icon: 'open_in_full' }),
    createContextMenuItem(t('common.copy_link'), { id: 'copy-link', icon: 'link', disabled: !webUrl }),
    createContextMenuItem(t('common.open_in_browser'), { id: 'open-browser', icon: 'open_in_new', disabled: !webUrl }),
    ...(favorite.value
      ? [createContextMenuItem(t(favorite.value.saved ? 'library.unfavorite_playlist' : 'library.favorite_playlist'), {
          id: 'favorite',
          icon: favorite.value.saved ? 'heart_minus' : 'favorite',
          disabled: favorite.value.saved === null,
        })]
      : []),
  ]
})

/** favoriteTarget 只给远端歌单（对齐 Android：本地歌单、歌手、专辑以外的内容不能收藏） */
function open(event: MouseEvent, target: CollectionMenuTarget, favoriteTarget?: PlaylistFavoriteTarget | null) {
  event.preventDefault()
  event.stopPropagation()
  menu.value = { open: true, x: event.clientX, y: event.clientY, target }
  const request = ++favoriteRequest
  favorite.value = favoriteTarget ? { target: favoriteTarget, saved: null } : null
  if (!favoriteTarget) return
  isPlaylistFavorite(favoriteTarget)
    .then((saved) => { if (request === favoriteRequest && favorite.value) favorite.value.saved = saved })
    .catch((error) => {
      log.warn('load favorite state failed:', error)
      if (request === favoriteRequest) favorite.value = null
    })
}

/// 卡片上收藏不带曲目快照（与 Android 一致），打开详情页加载完后会自动补上
async function toggleFavorite() {
  const current = favorite.value
  if (!current || current.saved === null) return
  const next = !current.saved
  await setPlaylistFavorite(current.target, [], next)
  toast.show(t(next ? 'library.favorite_added' : 'library.favorite_removed'), 'success')
}

async function handleClick(item: ContextMenuActionItem) {
  const target = menu.value.target
  if (!target) return
  try {
    if (item.id === 'open') await router.push(target.route)
    else if (item.id === 'copy-link' && target.webUrl) {
      await writeClipboardText(target.webUrl)
      toast.success(t('player.copied'))
    } else if (item.id === 'open-browser' && target.webUrl) await openExternalUrl(target.webUrl)
    else if (item.id === 'favorite') await toggleFavorite()
  } catch (error) {
    log.warn('collection menu action failed:', error)
    toast.error(item.id === 'copy-link' ? t('player.copy_failed') : String(error))
  }
}

defineExpose({ open })
</script>

<template>
  <ModContextMenu v-model:open="menu.open" :x="menu.x" :y="menu.y" :items="items" :subject="subject" @click="handleClick" />
</template>
