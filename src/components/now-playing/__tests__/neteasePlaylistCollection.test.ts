// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { computed, createApp, defineComponent, h, nextTick, ref, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import type { NeteaseRemotePlaylist, NeteaseSyncSong } from '@/modules/netease/playlistSync'

const current = ref<NeteaseSyncSong | null>(null)
const selected = ref<number | null>(null)
const pending = ref(false)
const playlists = ref<NeteaseRemotePlaylist[]>([{ id: 91, name: 'Mine', trackCount: 1 }])
const load = vi.fn()
const collect = vi.fn((_playlist: NeteaseRemotePlaylist, _song: NeteaseSyncSong) => true)
const goBackToMain = vi.fn()
const hideMoreSheet = vi.fn()

vi.mock('@/stores/auth', () => ({ useAuthStore: () => ({ netease: { loggedIn: true } }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: vi.fn() }) }))
vi.mock('@/composables/useNeteaseSyncPlaylists', () => ({
  useNeteaseSyncPlaylists: () => ({ playlists, loading: ref(false), error: ref(null), load, cancel: vi.fn() }),
  useNeteasePlaylistCollection: () => ({
    collecting: ref(false), collect, currentSong: computed(() => current.value),
    selectedId: computed(() => selected.value), audioPending: computed(() => pending.value),
  }),
}))
vi.mock('@/components/now-playing/sheetContext', () => ({
  useNowPlayingSheetContext: () => ({ goBackToMain, hideMoreSheet }),
}))
vi.mock('@/components/library/NeteasePlaylistPickerList.vue', () => ({
  default: defineComponent({
    props: { playlists: { type: Array, default: () => [] }, disabled: Boolean },
    emits: ['select', 'retry'],
    setup: (props, { emit }) => () => h('div', { class: 'picker', 'data-disabled': String(props.disabled) }, (props.playlists as NeteaseRemotePlaylist[])
      .map(playlist => h('button', { class: 'pick', onClick: () => emit('select', playlist) }, playlist.name))),
  }),
}))

const song = (neteaseId: number): NeteaseSyncSong => ({ neteaseId, name: `song-${neteaseId}`, artist: 'artist', durationMs: 1000 })

/** 选中并装载好了这首（null 表示没有可收藏的歌） */
function play(item: NeteaseSyncSong | null) {
  current.value = item
  selected.value = item?.neteaseId ?? null
  pending.value = false
}

let app: App | null = null
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.clearAllMocks()
})

async function mount(lockedId: number | null) {
  const { default: NowPlayingNeteasePlaylist } = await import('../NowPlayingNeteasePlaylist.vue')
  const root = document.createElement('div')
  document.body.append(root)
  app = createApp({ render: () => h(NowPlayingNeteasePlaylist, { lockedId }) })
  app.use(createI18n({ legacy: false, locale: 'en', missingWarn: false, fallbackWarn: false, messages: { en: {} } }))
  app.mount(root)
  await nextTick()
  return root
}

describe('NowPlayingNeteasePlaylist', () => {
  it('goes back instead of offering a song that became current after the menu was clicked', async () => {
    // 点击时是 5，主菜单离场期间切到了同样能收藏的 6
    play(song(6))
    await mount(5)

    expect(goBackToMain).toHaveBeenCalled()
    expect(load).not.toHaveBeenCalled()
  })

  it('submits the song that was clicked and leaves when the song changes before submitting', async () => {
    play(song(5))
    const root = await mount(5)
    expect(goBackToMain).not.toHaveBeenCalled()
    expect(load).toHaveBeenCalledOnce()

    root.querySelector<HTMLButtonElement>('.pick')!.click()
    expect(collect).toHaveBeenCalledWith(playlists.value[0], song(5))
    expect(hideMoreSheet).toHaveBeenCalledOnce()

    play(song(6))
    await nextTick()
    expect(goBackToMain).toHaveBeenCalled()
    root.querySelector<HTMLButtonElement>('.pick')!.click()
    expect(collect).toHaveBeenCalledOnce()
  })

  it('stays while the same song reloads and only submits once its audio is back', async () => {
    play(song(5))
    const root = await mount(5)
    // 断流重载：选中的仍是 5，但音频还没重新装载
    current.value = null
    pending.value = true
    await nextTick()
    expect(goBackToMain).not.toHaveBeenCalled()
    expect(root.querySelector('.picker')!.getAttribute('data-disabled')).toBe('true')
    root.querySelector<HTMLButtonElement>('.pick')!.click()
    expect(collect).not.toHaveBeenCalled()

    play(song(5))
    await nextTick()
    expect(root.querySelector('.picker')!.getAttribute('data-disabled')).toBe('false')
    root.querySelector<HTMLButtonElement>('.pick')!.click()
    expect(collect).toHaveBeenCalledWith(playlists.value[0], song(5))
    expect(goBackToMain).not.toHaveBeenCalled()
  })

  it('goes back when the reloaded song turns out to play another source', async () => {
    play(song(5))
    await mount(5)
    current.value = null
    pending.value = true
    await nextTick()
    // 装载完成，但换成了本地或其他平台的音频
    pending.value = false
    await nextTick()
    expect(goBackToMain).toHaveBeenCalled()
  })

  it('goes back when nothing collectable was clicked', async () => {
    play(null)
    await mount(null)
    expect(goBackToMain).toHaveBeenCalled()
    expect(load).not.toHaveBeenCalled()
  })
})
