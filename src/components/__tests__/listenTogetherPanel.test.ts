// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, type App } from 'vue'
import ListenTogetherPanel from '../ListenTogetherPanel.vue'

const lt = reactive({
  connectionState: 'disconnected' as 'disconnected' | 'connecting' | 'connected',
  roomId: null as string | null,
  get isConnected() { return this.connectionState === 'connected' },
  nickname: 'neri',
  roomState: null, role: null, sessionError: null, lastSyncEventType: null, lastSyncAt: null, lastReconnectAt: null,
  checkClipboardInvite: async () => null,
  leaveRoom: vi.fn(),
})
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => lt }))
vi.mock('@/stores/listenTogether/protocol', () => ({
  LT_NICKNAME_MAX_LENGTH: 24, isValidLtNickname: () => true, parseLtInvite: () => null,
}))
vi.mock('@/stores/lan', () => ({ useLanStore: () => ({ active: false, isHost: false, init: async () => {} }) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('../listen-together/LanLobby.vue', () => ({ default: { render: () => null } }))
vi.mock('../listen-together/LanRoomView.vue', () => ({ default: { render: () => null } }))

let app: App | null = null
beforeEach(() => {
  vi.clearAllMocks()
  vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {} })
  app = createApp({ render: () => h(ListenTogetherPanel, { open: true }) })
  app.mount(document.body.appendChild(document.createElement('div')))
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

const leave = () => document.querySelector<HTMLButtonElement>('.lt-leave')
const inviteInput = () => document.querySelector('#lt-invite')

async function set(connectionState: typeof lt.connectionState, roomId: string | null) {
  lt.connectionState = connectionState
  lt.roomId = roomId
  await nextTick()
}

describe('ListenTogetherPanel', () => {
  it.each(['connecting', 'disconnected'] as const)('can leave a room whose channel is %s', async (state) => {
    await set(state, 'ABC123')
    // 还在房间里，不能再显示建房、加入的表单
    expect(inviteInput()).toBeNull()
    leave()!.click()
    expect(lt.leaveRoom).toHaveBeenCalledOnce()
  })

  it('offers no leave button before there is a room', async () => {
    await set('connecting', null)
    expect(leave()).toBeNull()
    await set('disconnected', null)
    expect(leave()).toBeNull()
    expect(inviteInput()).not.toBeNull()
  })
})
