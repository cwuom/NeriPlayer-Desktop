import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, reactive } from 'vue'
import { EMPTY_LAN_STATE, type LanUiState } from '../types'

const mocks = vi.hoisted(() => ({
  calls: [] as Array<[string, Record<string, unknown> | undefined]>,
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  toasts: [] as string[],
  failures: new Map<string, unknown>(),
  answers: new Map<string, unknown>(),
  discoveryGate: null as Promise<void> | null,
  takeover: null as Record<string, (...args: unknown[]) => void> | null,
  player: null as Record<string, unknown> | null,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: async (command: string, args?: Record<string, unknown>) => {
    mocks.calls.push([command, args])
    if (command === 'lan_discovery' && mocks.discoveryGate) await mocks.discoveryGate
    if (mocks.failures.has(command)) throw mocks.failures.get(command)
    return command === 'lan_state' ? { ...EMPTY_LAN_STATE } : mocks.answers.get(command)
  },
  convertFileSrc: (path: string) => `asset://${path}`,
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (name: string, callback: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(name, callback)
    return () => mocks.listeners.delete(name)
  },
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string, params?: Record<string, unknown>) => (params?.code ? `unknown:${params.code}` : key.endsWith('NOPE') ? key : `t:${key}${params?.count ? `:${params.count}` : ''}`) } } }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: (text: string) => mocks.toasts.push(text), show: (text: string) => mocks.toasts.push(text) }) }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => ({ nickname: 'Desk' }) }))
vi.mock('@/stores/player/lanTakeover', () => ({ setLanTakeover: (next: Record<string, (...args: unknown[]) => void> | null) => { mocks.takeover = next } }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))

import { isValidLanNickname, normalizeLanAddress, useLanStore } from '../index'

const track = (id: string) => ({ stableKey: `netease:${id}`, channelId: 'netease', audioId: id, name: id, artist: 'A', durationMs: 1000 })

function roomState(overrides: Partial<LanUiState> = {}): LanUiState {
  return {
    ...EMPTY_LAN_STATE,
    phase: 'CONNECTED',
    selfId: 'me',
    engineGeneration: 7,
    room: {
      id: 'r', name: 'Room',
      members: [{ clientId: 'me', username: 'Me', volume: 0.4 }, { clientId: 'h', username: 'H', isAdmin: true }],
      permissions: { playPause: true, seek: true, volume: false },
      playback: { track: track('2'), positionSeconds: 3, playing: true, revision: 4 },
      queue: { revision: 2, currentId: 'b', entries: [{ id: 'a', track: track('1') }, { id: 'b', track: track('2') }] },
    },
    ...overrides,
  }
}

function emit(state: LanUiState) {
  mocks.listeners.get('lan:state')!({ payload: state })
}

describe('lan store', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    mocks.calls.length = 0
    mocks.toasts.length = 0
    mocks.listeners.clear()
    mocks.failures.clear()
    mocks.answers.clear()
    mocks.takeover = null
    mocks.player = reactive({
      volume: 1, queue: [] as unknown[], queueIndex: 0, repeatMode: 'off', shuffleEnabled: false, isPlaying: false,
      queueDisplayIndices: [] as number[], queueDisplayCurrentIndex: -1,
      currentTrack: { id: 'netease:1', title: 'One', artist: 'A', album: '', durationMs: 1000, coverUrl: '', audioUrl: '', source: 'netease' },
      livePositionMs: () => 12_000,
      playbackGenerationFloor: () => 4242,
      setVolume(value: number) { this.volume = value },
      playbackSpeed: 1, speeds: [] as number[],
      setSpeed(value: number) { (this.speeds as number[]).push(value); return Promise.resolve() },
      heartbeatEnabled: false,
      heartbeatOff: [] as unknown[],
      setHeartbeatEnabled(enabled: boolean, options: unknown) {
        (this.heartbeatOff as unknown[]).push(options)
        this.heartbeatEnabled = enabled
        return true
      },
      trackEnds: [] as unknown[],
      stopLanAtTrackEnd(last: unknown) { (this.trackEnds as unknown[]).push(last) },
      adopted: [] as unknown[],
      adoptLanPlayback(snapshot: unknown) { (this.adopted as unknown[]).push(snapshot) },
      resolveShareableStreamUrls: async () => ['https://cdn/a.mp3#q'],
    })
  })

  it('validates nicknames and manual addresses like Android', () => {
    expect(isValidLanNickname('  ')).toBe(false)
    expect(isValidLanNickname('a'.repeat(25))).toBe(false)
    expect(isValidLanNickname(' Desk ')).toBe(true)
    expect(normalizeLanAddress('192.168.1.2:4000')).not.toBeNull()
    expect(normalizeLanAddress('')).toBeNull()
  })

  it('passes the end notices of the host to the sleep timer only while in a room', async () => {
    const lan = useLanStore()
    await lan.init()
    const end = (last: boolean) => mocks.listeners.get('lan:track_end')!({ payload: last })
    end(true)
    expect(mocks.player!.trackEnds).toEqual([])
    emit(roomState())
    end(false)
    end(true)
    expect(mocks.player!.trackEnds).toEqual([false, true])
    emit({ ...EMPTY_LAN_STATE })
    end(true)
    expect(mocks.player!.trackEnds).toEqual([false, true])
  })

  it('attaches to the player while in a room and hands control back on leave', async () => {
    const lan = useLanStore()
    await lan.init()
    expect(mocks.calls[0][0]).toBe('lan_state')
    emit(roomState())
    expect(lan.active).toBe(true)
    expect(mocks.takeover).not.toBeNull()
    expect(mocks.player!.volume).toBe(0.4)
    const adopted = (mocks.player!.adopted as Array<{ index: number, generation: number }>).at(-1)!
    expect(adopted.index).toBe(1)
    expect(adopted.generation).toBe(7)

    mocks.player!.playbackSpeed = 1.5
    emit({ ...EMPTY_LAN_STATE, engineGeneration: 9 })
    expect(lan.active).toBe(false)
    expect(mocks.takeover).toBeNull()
    // 房间里改过的倍速偏好离房后重新生效
    expect(mocks.player!.speeds).toEqual([1.5])
    expect((mocks.player!.adopted as Array<{ generation: number, detached?: boolean }>).at(-1)).toMatchObject({ generation: 9, detached: true })
  })

  it('turns heartbeat mode off once when a room takes over playback', async () => {
    const lan = useLanStore()
    await lan.init()
    mocks.player!.heartbeatEnabled = true
    emit(roomState())
    emit(roomState({ engineGeneration: 8 }))
    expect(mocks.player!.heartbeatEnabled).toBe(false)
    expect(mocks.player!.heartbeatOff).toEqual([{ restoreQueue: false }])
    expect(mocks.toasts).toEqual(['t:player.heartbeat_room_auto_disabled'])
  })

  it('reports local volume changes to the room for this device only', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState())
    mocks.player!.volume = 0.8
    await Promise.resolve()
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(mocks.calls.find(([command]) => command === 'lan_set_volume')?.[1]).toEqual({ value: 0.8, member: 'me' })
  })

  it('turns player controls into room requests', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState({ outputPlaying: true }))
    const takeover = mocks.takeover!
    takeover.toggle()
    takeover.seek(30_000)
    takeover.next()
    takeover.previous()
    takeover.playQueueItem(0)
    takeover.remove(1)
    takeover.clear()
    takeover.setMode('all', true)
    takeover.pause()
    takeover.suspend()
    await new Promise(resolve => setTimeout(resolve, 0))
    const sent = mocks.calls.filter(([command]) => command !== 'lan_state')
    expect(sent.map(([command, args]) => [command, args?.intent ?? (args?.edit as { type?: string })?.type])).toEqual([
      ['lan_request_playback', 'TOGGLE'],
      ['lan_request_playback', 'SEEK'],
      ['lan_queue_edit', 'STEP'],
      ['lan_queue_edit', 'STEP'],
      ['lan_queue_edit', 'SELECT'],
      ['lan_queue_edit', 'REMOVE'],
      ['lan_queue_edit', 'REMOVE'],
      ['lan_queue_edit', 'MODE'],
      ['lan_request_playback', 'PAUSE'],
      ['lan_suspend', undefined],
    ])
    expect(sent[1][1]?.positionSeconds).toBe(30)
    expect(sent[2][1]?.edit).toMatchObject({ placement: 'next', baseRevision: 2 })
    expect(sent[7][1]?.edit).toMatchObject({ repeatMode: 2, shuffleEnabled: true })
  })

  it('denies controls the host has not granted and explains failures', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState({ room: { ...roomState().room!, permissions: { playPause: false, seek: false, volume: false } } }))
    expect(lan.canTogglePlayback).toBe(false)
    lan.request('PAUSE', null, 0)
    lan.request('SEEK', null, 1)
    // 睡眠定时等安全暂停不看房间权限
    mocks.takeover!.suspend()
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(mocks.calls.some(([command]) => command === 'lan_suspend')).toBe(true)
    // 挂起后按播放只恢复本机，同样不看房间权限
    const denied = roomState({ room: { ...roomState().room!, permissions: { playPause: false, seek: false, volume: false } } })
    emit({ ...denied, audioSuspended: true, error: 'AUDIO_SUSPENDED' })
    // 房间播放键也要能按，不然只能去找高级里的重新同步
    expect(lan.canTogglePlayback).toBe(true)
    mocks.takeover!.toggle()
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(mocks.calls.find(([command]) => command === 'lan_request_playback')?.[1]).toMatchObject({ intent: 'TOGGLE' })
    expect(mocks.toasts).toEqual(['t:lan.errors.DENIED', 't:lan.errors.DENIED', 't:lan.errors.AUDIO_SUSPENDED'])
    expect(lan.errorText('NOPE')).toBe('unknown:NOPE')
    expect(lan.errorText(null)).toBe('')
    mocks.failures.set('lan_join', 'CLOUD_ACTIVE')
    await lan.join('10.0.0.2:4000', null, 'Desk')
    expect(mocks.toasts.at(-1)).toBe('t:lan.errors.CLOUD_ACTIVE')
  })

  it('creates a room from the current queue and publishes the host source', async () => {
    mocks.player!.queue = [mocks.player!.currentTrack]
    const lan = useLanStore()
    await lan.init()
    await lan.host(' Desk ')
    const hosted = mocks.calls.find(([command]) => command === 'lan_host')![1]!.request as Record<string, unknown>
    expect(hosted).toMatchObject({ name: 'Desk', currentIndex: 0, positionSeconds: 12 })
    // 冷启动时后端代际从 0 起算，入房前要抬到前端的请求号基线
    expect(mocks.calls.find(([command]) => command === 'lan_host')![1]!.generationFloor).toBe(4242)
    emit(roomState({ hosting: true }))
    mocks.listeners.get('lan:host_source')!({ payload: { request: 51, generation: 5, track: track('1') } })
    await new Promise(resolve => setTimeout(resolve, 0))
    const published = mocks.calls.find(([command]) => command === 'lan_publish_source')![1]
    expect(published).toMatchObject({ request: 51, source: { kind: 'url', url: 'https://cdn/a.mp3' } })
  })

  it('shares the downloaded copy of a server song and only then asks the server', async () => {
    const song = { ...(mocks.player!.currentTrack as object), id: 'subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', source: 'subsonic' }
    let downloaded: { filePath: string } | undefined = { filePath: '/dl/song.flac' }
    Object.assign(mocks.player!, { currentTrack: song, queue: [song], downloadedTrackForPlayback: () => downloaded })
    const lan = useLanStore()
    await lan.init()
    await lan.host('Desk')
    const { tracks } = mocks.calls.find(([command]) => command === 'lan_host')![1]!.request as { tracks: Array<{ stableKey: string }> }
    emit(roomState({ hosting: true }))
    const askSource = async (request: number) => {
      mocks.listeners.get('lan:host_source')!({ payload: { request, generation: 5, track: { stableKey: tracks[0].stableKey, channelId: 'subsonic' } } })
      await new Promise(resolve => setTimeout(resolve, 0))
    }

    await askSource(61)
    expect(mocks.calls.find(([command]) => command === 'lan_publish_source')?.[1]).toMatchObject({ request: 61, source: { kind: 'file', path: '/dl/song.flac' } })
    expect(mocks.calls.some(([command]) => command === 'get_subsonic_audio_source')).toBe(false)

    downloaded = undefined
    await askSource(62)
    expect(mocks.calls.some(([command]) => command === 'get_subsonic_audio_source')).toBe(true)
  })

  it('asks the server only when the downloaded copy itself cannot be opened', async () => {
    const song = { ...(mocks.player!.currentTrack as object), id: 'subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', source: 'subsonic' }
    Object.assign(mocks.player!, { currentTrack: song, queue: [song], downloadedTrackForPlayback: () => ({ filePath: '/drive/song.webm' }) })
    mocks.failures.set('get_local_audio_info', 'IO error: No such file or directory (os error 2)')
    const url = 'https://neri-server.invalid/v1/11111111-1111-4111-8111-111111111111/stream/QWJD'
    mocks.answers.set('get_subsonic_audio_source', { url, details: { suffix: 'flac' } })
    const lan = useLanStore()
    await lan.init()
    await lan.host('Desk')
    const { tracks } = mocks.calls.find(([command]) => command === 'lan_host')![1]!.request as { tracks: Array<{ stableKey: string }> }
    emit(roomState({ hosting: true }))
    const publishedFor = async (request: number) => {
      mocks.listeners.get('lan:host_source')!({ payload: { request, generation: 5, track: { stableKey: tracks[0].stableKey, channelId: 'subsonic' } } })
      await new Promise(resolve => setTimeout(resolve, 0))
      return mocks.calls.find(([command, args]) => command === 'lan_publish_source' && args?.request === request)?.[1]?.source
    }

    expect(await publishedFor(61)).toEqual({ kind: 'url', url })

    // 能播但认不出格式的文件照样用
    mocks.failures.set('get_local_audio_info', 'Metadata error: No format could be determined from the provided file')
    expect(await publishedFor(62)).toEqual({ kind: 'file', path: '/drive/song.webm' })
  })

  it('creates a shuffled room in the order this device was going to play', async () => {
    const tracks = ['1', '2', '3'].map(id => ({ ...(mocks.player!.currentTrack as object), id: `netease:${id}`, title: id }))
    Object.assign(mocks.player!, {
      queue: tracks, queueIndex: 0, currentTrack: tracks[0], shuffleEnabled: true,
      queueDisplayIndices: [2, 0, 1], queueDisplayCurrentIndex: 1,
    })
    const lan = useLanStore()
    await lan.init()
    await lan.host('Desk')
    const request = mocks.calls.find(([command]) => command === 'lan_host')![1]!.request as {
      tracks: Array<{ stableKey: string }>, currentIndex: number, shuffleEnabled: boolean
    }
    expect(request.tracks.map(item => item.stableKey)).toEqual(['netease:3', 'netease:1', 'netease:2'])
    expect(request.currentIndex).toBe(1)
    expect(request.shuffleEnabled).toBe(true)
  })

  it('reports an unresolvable host source to the room', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState({ hosting: true }))
    mocks.listeners.get('lan:host_source')!({ payload: { request: 61, generation: 6, track: { ...track('x'), stableKey: 'local:x', channelId: 'local' } } })
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(mocks.calls.find(([command]) => command === 'lan_source_failed')?.[1]).toEqual({ request: 61, code: 'SOURCE' })
  })

  it('toggles discovery once and clears nearby rooms when stopped', async () => {
    const lan = useLanStore()
    await lan.init()
    await lan.setDiscovery(true)
    await lan.setDiscovery(true)
    mocks.listeners.get('lan:nearby')!({ payload: [{ key: 'r', name: 'R', address: '10.0.0.2', port: 1 }] })
    expect(lan.nearby).toHaveLength(1)
    await lan.setDiscovery(false)
    expect(lan.nearby).toEqual([])
    expect(mocks.calls.filter(([command]) => command === 'lan_discovery')).toHaveLength(2)
    lan.nudge(20)
    lan.resync()
    lan.setPermissions({ volume: true })
    lan.setVolume(2)
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(mocks.calls.find(([command]) => command === 'lan_set_volume')?.[1]).toEqual({ value: 1, member: null })
  })

  it('shows the result of the latest discovery change when an earlier one fails late', async () => {
    const lan = useLanStore()
    await lan.init()
    let open = () => {}
    mocks.discoveryGate = new Promise(resolve => { open = resolve })
    mocks.failures.set('lan_discovery', 'busy')
    const changes = [lan.setDiscovery(true), lan.setDiscovery(false), lan.setDiscovery(true)]
    await Promise.resolve()
    open()
    await changes[0]
    mocks.failures.delete('lan_discovery')
    mocks.discoveryGate = null
    await Promise.all(changes)
    expect(lan.discovering).toBe(true)
    expect(mocks.toasts).toEqual([])
  })

  it('applies quick discovery changes one after another, even after one fails', async () => {
    const lan = useLanStore()
    await lan.init()
    const sent = () => mocks.calls.filter(([command]) => command === 'lan_discovery').map(([, args]) => args?.enabled)
    let open = () => {}
    mocks.discoveryGate = new Promise((resolve) => { open = resolve })
    const starting = lan.setDiscovery(true)
    const stopping = lan.setDiscovery(false)
    await nextTick()
    expect(sent()).toEqual([true])
    mocks.failures.set('lan_discovery', 'boom')
    open()
    await Promise.all([starting, stopping])
    expect(sent()).toEqual([true, false])

    mocks.discoveryGate = null
    mocks.failures.delete('lan_discovery')
    await lan.setDiscovery(true)
    expect(sent()).toEqual([true, false, true])
    expect(lan.discovering).toBe(true)
  })

  it('shows the host presentation to members and the playing track before the queue arrives', async () => {
    const lan = useLanStore()
    await lan.init()
    const base = roomState()
    emit({ ...base, room: { ...base.room!, queue: undefined } })
    let adopted = (mocks.player!.adopted as Array<{ tracks: Array<{ id: string, title: string }>, index: number, repeat: string }>).at(-1)!
    expect(adopted.index).toBe(0)
    expect(adopted.tracks.map(item => item.id)).toEqual(['netease:2'])
    expect(adopted.repeat).toBe('off')

    mocks.listeners.get('lan:presentation')!({ payload: { trackKey: 'netease:2', name: 'Shared', artist: '', album: '', coverPath: '/c.jpg' } })
    emit({ ...base, room: { ...base.room!, playback: { ...base.room!.playback!, track: undefined, positionSeconds: undefined } } })
    await new Promise(resolve => setTimeout(resolve, 0))
    adopted = (mocks.player!.adopted as typeof adopted[]).at(-1)!
    expect(adopted.index).toBe(1)
    expect(adopted.tracks[1]).toMatchObject({ title: 'Shared', artist: 'A', coverUrl: 'asset:///c.jpg' })
    expect(adopted.tracks[0].title).toBe('1')

    mocks.takeover!.toggle()
    await new Promise(resolve => setTimeout(resolve, 0))
    const toggled = mocks.calls.find(([command]) => command === 'lan_request_playback')![1]!
    expect((toggled.track as { stableKey: string }).stableKey).toBe('netease:2')
  })

  describe('many songs added at once', () => {
    const online = (id: number) => ({ id: `netease:${id}`, title: `${id}`, artist: 'A', album: '', durationMs: 1000, coverUrl: '', audioUrl: '', source: 'netease' })
    const songs = (count: number) => Array.from({ length: count }, (_, index) => online(100 + index))
    const settle = () => new Promise(resolve => setTimeout(resolve, 20))
    const inserted = () => mocks.calls.filter(([command]) => command === 'lan_queue_edit')
      .map(([, args]) => args!.edit as { type: string, placement: string, tracks: Array<{ audioId: string }> })
    async function enter(acceptsBatch: boolean, overrides: Partial<LanUiState> = {}) {
      const lan = useLanStore()
      await lan.init()
      const state = roomState(overrides)
      emit({ ...state, room: { ...state.room!, queue: { ...state.room!.queue!, acceptsBatch } } })
      return mocks.takeover!
    }

    it('reach the room in one message with their order', async () => {
      const takeover = await enter(true)
      songs(300).forEach(track => takeover.addEnd(track))
      // 排在下一首的歌是倒着加的
      songs(3).reverse().forEach(track => takeover.addNext(track))
      await settle()
      expect(inserted().map(edit => [edit.type, edit.placement, edit.tracks.length])).toEqual([['INSERT', 'end', 300], ['INSERT', 'next', 3]])
      expect(inserted()[0].tracks.map(item => item.audioId)).toEqual(songs(300).map(item => item.title))
      expect(inserted()[1].tracks.map(item => item.audioId)).toEqual(['100', '101', '102'])
      expect(mocks.toasts).toEqual([])
    })

    it('go one by one to an older host, and the ones left out are told', async () => {
      const takeover = await enter(false)
      songs(130).forEach(track => takeover.addEnd(track))
      await settle()
      expect(inserted().map(edit => edit.tracks.map(item => item.audioId))).toEqual(songs(100).map(item => [item.title]))
      expect(mocks.toasts).toEqual(['t:lan.songs_refused:30'])
    })

    it('stop going to an older host once the room has been left', async () => {
      const takeover = await enter(false)
      const batch = takeover.addAllNext(songs(20))
      while (inserted().length < 3) await Promise.resolve()
      emit({ ...EMPTY_LAN_STATE })
      emit(roomState({ engineGeneration: 8 }))
      expect(await batch).toBeNull()
      await settle()
      expect(inserted()).toHaveLength(3)
    })

    it('leave out only the songs the room cannot share or nobody wants any more', async () => {
      const takeover = await enter(true)
      let wanted = true
      takeover.addEnd(online(5))
      takeover.addEnd({ ...online(6), id: 'local:/m/x.flac', source: 'local', audioUrl: '/m/x.flac' })
      takeover.addEnd({ ...online(7), id: 'qq:1', source: 'qq' })
      takeover.addEnd(online(8), () => wanted)
      wanted = false
      takeover.addEnd(online(9))
      await settle()
      expect(inserted().map(edit => edit.tracks.map(item => item.audioId))).toEqual([['5', '9']])
      expect(mocks.toasts).toEqual(['t:lan.songs_refused:2'])
    })

    it.each([['addNext', 'next'], ['addEnd', 'end']] as const)('leave the playing song alone before the room queue has arrived (%s)', async (add, placement) => {
      const lan = useLanStore()
      await lan.init()
      const { room } = roomState()
      emit(roomState({ room: { ...room!, queue: undefined } }))
      const chosen = [online(2), online(5), online(6)]
      // 排在下一首的歌是倒着加的，旧版主控每首都插在正在播放的歌后面，也是倒着交
      for (const track of placement === 'next' ? [...chosen].reverse() : chosen) mocks.takeover![add](track)
      await settle()
      expect(inserted().map(edit => [edit.placement, edit.tracks[0].audioId]))
        .toEqual((placement === 'next' ? ['6', '5'] : ['5', '6']).map(id => [placement, id]))
      expect(mocks.toasts).toEqual([])
    })

    it('start in their order in a room where nothing was played yet', async () => {
      const lan = useLanStore()
      await lan.init()
      const { room } = roomState()
      emit(roomState({ room: { ...room!, queue: undefined, playback: undefined } }))
      expect(await mocks.takeover!.addAllNext([online(5), online(6)])).toEqual({ added: 2, refused: 0 })
      expect(inserted().map(edit => [edit.placement, edit.tracks[0].audioId])).toEqual([['end', '5'], ['end', '6']])
    })

    it('are refused once when members may not edit the queue', async () => {
      const takeover = await enter(false, { room: { ...roomState().room!, permissions: { playPause: true, seek: false, volume: false } } })
      songs(5).forEach(track => takeover.addEnd(track))
      await settle()
      expect(inserted()).toEqual([])
      expect(mocks.toasts).toEqual(['t:lan.errors.DENIED'])
    })
  })

  it('maps tracks a member picks and refuses files other devices cannot reach', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState())
    const takeover = mocks.takeover!
    const online = (id: string) => ({ id: `netease:${id}`, title: id, artist: 'A', album: '', durationMs: 1000, coverUrl: '', audioUrl: '', source: 'netease' })
    const settle = () => new Promise(resolve => setTimeout(resolve, 10))
    takeover.playTrack(online('1'))
    await settle()
    takeover.playTrack(online('9'))
    takeover.addNext(online('9'))
    takeover.addEnd(online('9'))
    await settle()
    takeover.addEnd({ ...online('x'), id: 'local:/m/x.flac', source: 'local', audioUrl: '/m/x.flac' })
    await settle()
    takeover.addEnd({ ...online('q'), id: 'qq:1', source: 'qq' })
    await settle()
    takeover.playQueue([{ ...online('x'), id: 'local:/m/x.flac', source: 'local' }, online('7'), online('8')], 2)
    await settle()
    takeover.playQueue([{ ...online('q'), id: 'qq:1', source: 'qq' }], 0)
    takeover.resume()
    takeover.move(0, 1)
    takeover.move(1, 1)
    await settle()
    const edits = mocks.calls.filter(([command]) => command === 'lan_queue_edit').map(([, args]) => args!.edit as Record<string, unknown>)
    expect(edits.map(edit => [edit.type, edit.placement ?? edit.targetId ?? edit.currentIndex])).toEqual([
      ['SELECT', 'a'],
      ['REPLACE_CURRENT', undefined],
      ['INSERT', 'next'],
      ['INSERT', 'end'],
      ['REPLACE', 1],
      ['MOVE', 'after'],
    ])
    // 本地曲目要先算摘要，提示的先后不固定
    expect([...mocks.toasts].sort()).toEqual(['t:lan.errors.PRIVATE_SOURCE', 't:lan.errors.UNSUPPORTED_TRACK', 't:lan.errors.UNSUPPORTED_TRACK'])
    expect(mocks.calls.filter(([command]) => command === 'lan_request_playback').map(([, args]) => args!.intent)).toEqual(['PLAY_PAUSE'])
  })

  it('sends a selection one by one so that it plays in its own order', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState())
    const online = (id: string) => ({ id: `netease:${id}`, title: id, artist: '', album: '', durationMs: 1, coverUrl: '', audioUrl: '', source: 'netease' })
    const file = { ...online('x'), id: 'local:/m/x.flac', source: 'local', audioUrl: '/m/x.flac' }
    const addAllNext = (tracks: unknown[]) => mocks.takeover!.addAllNext(tracks) as unknown as Promise<unknown>
    const sent = () => mocks.calls.filter(([command]) => command === 'lan_queue_edit')
      .map(([, args]) => args!.edit as { placement: string, tracks: Array<{ audioId: string }> })
      .map(edit => `${edit.placement} ${edit.tracks[0].audioId}`)

    // 2 正在播放，留在原处；成员的本地文件别的设备播不了
    expect(await addAllNext([online('5'), online('2'), file, online('1')])).toEqual({ added: 2, refused: 1 })
    expect(sent()).toEqual(['next 1', 'next 5'])

    mocks.calls.length = 0
    expect(await addAllNext(Array.from({ length: 130 }, (_, index) => online(`${100 + index}`)))).toEqual({ added: 100, refused: 30 })
    expect(sent()).toHaveLength(100)
    expect(sent()[0]).toBe('next 199')

    // 切到 1 时队列先到，播放状态还停在 2
    mocks.calls.length = 0
    const queue = roomState().room!.queue!
    const next = queue.entries!.find(entry => entry.track.audioId === '1')!
    emit(roomState({ room: { ...roomState().room!, queue: { ...queue, currentId: next.id } } }))
    expect(await addAllNext([online('1')])).toEqual({ added: 0, refused: 0 })
    expect(sent()).toEqual([])

    mocks.calls.length = 0
    emit(roomState({ room: { ...roomState().room!, playback: undefined, queue: { revision: 3, entries: [] } } }))
    expect(await addAllNext([online('5'), online('6')])).toEqual({ added: 2, refused: 0 })
    expect(sent()).toEqual(['end 5', 'end 6'])

    mocks.failures.set('lan_queue_edit', 'NOPE')
    expect(await addAllNext([online('5')])).toBeNull()
    mocks.calls.length = 0
    emit(roomState({ room: { ...roomState().room!, permissions: { playPause: true, seek: false, volume: false } } }))
    expect(await addAllNext([online('5')])).toBeNull()
    expect(sent()).toEqual([])
    expect(mocks.toasts.at(-1)).toBe('t:lan.errors.DENIED')
  })

  it('drops a slow queue mapping once a newer choice or leaving has replaced it', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState({ hosting: true }))
    const online = (id: string) => ({ id: `netease:${id}`, title: id, artist: '', album: '', durationMs: 1, coverUrl: '', audioUrl: '', source: 'netease' })
    // 映射是异步的：完成前用户已经点了队列里的另一首，随后又离开了房间
    mocks.takeover!.playQueue([online('5'), online('6')], 0)
    mocks.takeover!.playQueueItem(0)
    mocks.takeover!.addEnd(online('7'))
    mocks.takeover!.addEnd(online('8'), () => true)
    emit({ ...EMPTY_LAN_STATE })
    await new Promise(resolve => setTimeout(resolve, 10))
    const edits = mocks.calls.filter(([command]) => command === 'lan_queue_edit').map(([, args]) => (args!.edit as { type: string }).type)
    expect(edits).toEqual(['SELECT'])
  })

  it('asks again before adding a song whose queue may be gone by then', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState({ hosting: true }))
    const online = (id: string) => ({ id: `netease:${id}`, title: id, artist: '', album: '', durationMs: 1, coverUrl: '', audioUrl: '', source: 'netease' })
    let wanted = true
    mocks.takeover!.addEnd(online('5'), () => wanted)
    await new Promise(resolve => setTimeout(resolve, 10))
    mocks.takeover!.addEnd(online('6'), () => wanted)
    wanted = false
    await new Promise(resolve => setTimeout(resolve, 10))
    const added = mocks.calls.filter(([command]) => command === 'lan_queue_edit')
      .map(([, args]) => (args!.edit as { tracks: Array<{ audioId: string }> }).tracks[0].audioId)
    expect(added).toEqual(['5'])
  })

  it('knows its own list took over even when the room already held those songs', async () => {
    const lan = useLanStore()
    await lan.init()
    const online = (id: string) => ({ id: `netease:${id}`, title: id, artist: '', album: '', durationMs: 1, coverUrl: '', audioUrl: '', source: 'netease' })
    const replaced = () => (mocks.player!.adopted as Array<{ replaced: boolean }>).at(-1)!.replaced
    const room = async (revision: number, ...songs: string[]) => {
      emit(roomState({ room: { ...roomState().room!, queue: { revision, currentId: songs[0], entries: songs.map(id => ({ id, track: track(id) })) } } }))
      await nextTick()
      return replaced()
    }
    const play = async (...songs: string[]) => {
      mocks.takeover!.playQueue(songs.map(online), 0)
      await new Promise(resolve => setTimeout(resolve, 10))
    }
    expect(await room(2, '1', '2', '3')).toBe(false)

    await play('1', '2')
    // 主控还没处理，期间的其它状态更新不算
    expect(await room(2, '1', '2', '3')).toBe(false)
    expect(await room(3, '2', '1')).toBe(true)
    expect(await room(4, '1')).toBe(false)

    // 别人先改了队列，这次请求会被主控以过期拒绝；之后碰巧变成同样的歌也不算
    await play('5')
    expect(await room(5, '1', '2')).toBe(false)
    expect(await room(6, '5')).toBe(false)

    // 没有权限时请求没发出去
    emit(roomState({ room: { ...lan.room!, permissions: { playPause: true, seek: false, volume: false } } }))
    await play('5')
    expect(await room(7, '5')).toBe(false)
  })

  it('gives a member back the playback it had before joining', async () => {
    const lan = useLanStore()
    await lan.init()
    const before = mocks.player!.currentTrack
    mocks.player!.queue = [before]
    mocks.player!.shuffleEnabled = true
    await lan.join('10.0.0.2:4000', null, 'Desk')
    expect(mocks.calls.find(([command]) => command === 'lan_join')![1]).toMatchObject({ generationFloor: 4242 })
    emit(roomState())
    // 未离房就退出时落盘的是进房前的本机播放，而不是房间队列
    expect(mocks.takeover!.persistedSession()).toMatchObject({ index: 0, current: before, positionMs: 12_000, shuffle: true })
    emit({ ...EMPTY_LAN_STATE, engineGeneration: 11 })
    const restored = (mocks.player!.adopted as Array<Record<string, unknown>>).at(-1)!
    expect(restored).toMatchObject({ index: 0, positionMs: 12_000, generation: 11, detached: true, playing: false, shuffle: true })
    expect((restored.tracks as unknown[])).toHaveLength(1)
  })

  it('treats a member as a guest after an earlier room creation was rejected', async () => {
    const lan = useLanStore()
    await lan.init()
    const before = mocks.player!.currentTrack
    mocks.player!.queue = [before]
    mocks.failures.set('lan_host', 'OUTPUT')
    await lan.host('Desk')
    mocks.failures.delete('lan_host')
    await lan.join('10.0.0.2:4000', null, 'Desk')
    emit(roomState())
    expect(mocks.takeover!.persistedSession()).toMatchObject({ current: before })
    emit({ ...EMPTY_LAN_STATE, engineGeneration: 12 })
    const restored = (mocks.player!.adopted as Array<{ tracks: unknown[], detached?: boolean }>).at(-1)!
    expect(restored.detached).toBe(true)
    expect(restored.tracks).toEqual([before])
  })

  it('restores the playing track a member had after clearing its queue', async () => {
    const lan = useLanStore()
    await lan.init()
    const before = mocks.player!.currentTrack
    mocks.player!.queue = []
    mocks.player!.queueIndex = -1
    await lan.join('10.0.0.2:4000', null, 'Desk')
    emit(roomState())
    emit({ ...EMPTY_LAN_STATE, engineGeneration: 13 })
    const restored = (mocks.player!.adopted as Array<Record<string, unknown>>).at(-1)!
    expect(restored).toMatchObject({ tracks: [], index: -1, current: before, detached: true })
  })

  it('toasts each new room error once and stays quiet while loading', async () => {
    const lan = useLanStore()
    await lan.init()
    emit(roomState({ error: 'LOADING' }))
    emit(roomState({ error: 'SOURCE' }))
    emit(roomState({ error: 'SOURCE' }))
    expect(mocks.toasts).toEqual(['t:lan.errors.SOURCE'])
  })

  it('publishes local files by path and refuses to host without a track', async () => {
    const lan = useLanStore()
    await lan.init()
    mocks.player!.currentTrack = null
    await lan.host('Desk')
    expect(mocks.toasts).toEqual(['t:lan.errors.SOURCE'])
    const file = { id: 'local:/m/a.flac', title: 'a', artist: '', album: '', durationMs: 1, coverUrl: 'https://c/a.jpg', audioUrl: '/m/a.flac', source: 'local' }
    mocks.player!.currentTrack = file
    mocks.player!.queue = []
    await lan.host('Desk')
    const request = mocks.calls.find(([command]) => command === 'lan_host')![1]!.request as { tracks: Array<{ stableKey: string }>, currentIndex: number }
    expect(request.currentIndex).toBe(0)
    emit(roomState({ hosting: true }))
    expect(mocks.takeover!.persistedSession()).toBeNull()
    // 主控的本机输出决定房间进度，主控的安全暂停就是暂停房间
    mocks.takeover!.suspend()
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(mocks.calls.some(([command]) => command === 'lan_suspend')).toBe(false)
    expect(mocks.calls.find(([command]) => command === 'lan_request_playback')?.[1]).toMatchObject({ intent: 'PAUSE' })
    mocks.listeners.get('lan:host_source')!({ payload: { request: 81, generation: 8, track: { stableKey: request.tracks[0].stableKey, channelId: 'local' } } })
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(mocks.calls.find(([command]) => command === 'lan_publish_source')?.[1]).toEqual({
      request: 81, source: { kind: 'file', path: '/m/a.flac' }, coverUrl: 'https://c/a.jpg',
    })
  })
})
