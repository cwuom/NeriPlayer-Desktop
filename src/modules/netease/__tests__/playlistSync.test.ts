import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import {
  fetchNeteaseSyncPlaylists,
  isNeteasePlaybackPending,
  isNeteaseSyncLoginRequired,
  neteaseCollectionOutcome,
  neteaseCollectionSong,
  neteaseCollectionTargetId,
  neteaseSyncCandidates,
  neteaseSyncMessageText,
  neteaseSyncResultText,
  neteaseSyncResultTone,
  pendingSyncTracks,
  prepareNeteaseSyncPlan,
  resolveNeteaseSyncId,
  syncTracksToNetease,
  toNeteaseSyncSong,
  type NeteaseSyncResult,
} from '../playlistSync'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

function track(id: string, patch: Partial<TrackInfo> = {}): TrackInfo {
  return { id, title: 'song', artist: 'artist', album: '', durationMs: 1000, coverUrl: '', audioUrl: '', ...patch }
}

/** Android 同步来的本地歌曲：桌面端 id 是 Android 的数字 id，来源按本地处理 */
function synced(payload: Record<string, unknown>, patch: Partial<TrackInfo> = {}): TrackInfo {
  return track('11', { source: 'local', album: '__local_files__', syncPayload: { id: '11', ...payload }, ...patch })
}

function result(patch: Partial<NeteaseSyncResult> = {}): NeteaseSyncResult {
  return {
    totalSongs: 3,
    supportedSongs: 2,
    skippedUnsupported: 1,
    skippedExisting: 0,
    added: 2,
    failed: 0,
    message: null,
    targetPlaylistId: 91,
    rejectedSongIds: [],
    rejectionMessage: null,
    ...patch,
  }
}

const t = (key: string, params?: Record<string, unknown>) => (params ? `${key}:${JSON.stringify(params)}` : key)

describe('netease playlist sync', () => {
  beforeEach(() => invoke.mockReset())

  it('prefers the netease audio id carried by synced songs', () => {
    expect(resolveNeteaseSyncId(track('netease:71', { syncPayload: { channelId: 'NETEASE', audioId: '71', id: '0' } }))).toBe(71)
    expect(resolveNeteaseSyncId(track('', { syncPayload: { channel_id: 'netease', audio_id: 72 } }))).toBe(72)
    // audioId 无效时回到曲目自身的 id
    expect(resolveNeteaseSyncId(track('netease:invalid', { source: 'netease', syncPayload: { channelId: 'netease', audioId: 'invalid', id: '11' } }))).toBe(11)
    expect(resolveNeteaseSyncId(track('netease:0', { syncPayload: { channelId: 'netease', audioId: '0', id: '11' } }))).toBe(11)
  })

  it('uses the id of netease tracks and of legacy songs whose album marks them as netease', () => {
    expect(resolveNeteaseSyncId(track('netease:11'))).toBe(11)
    expect(resolveNeteaseSyncId(track('11', { source: 'netease' }))).toBe(11)
    expect(resolveNeteaseSyncId(synced({}, { album: 'NeteaseAlbum' }))).toBe(11)
    expect(resolveNeteaseSyncId(synced({ album: 'NeteaseAlbum' }))).toBe(11)
    expect(resolveNeteaseSyncId(synced({}, { album: 'neteaseAlbum' }))).toBeNull()
    expect(resolveNeteaseSyncId(track(''))).toBeNull()
  })

  it('falls back to a matched netease lyric id and then to a netease cover', () => {
    const local = track('/music/a.mp3', { source: 'local' })
    expect(resolveNeteaseSyncId({ ...local, syncPayload: { matchedLyricSource: 'CLOUD_MUSIC', matchedSongId: '72' } })).toBe(72)
    expect(resolveNeteaseSyncId({ ...local, syncPayload: { matched_lyric_source: 'netease', matched_song_id: '73' } })).toBe(73)
    expect(resolveNeteaseSyncId({ ...local, syncPayload: { matchedLyricSource: 'QQ_MUSIC', matchedSongId: '72' } })).toBeNull()
    expect(resolveNeteaseSyncId(synced({ matchedLyricSource: 'CLOUD_MUSIC', matchedSongId: 'invalid' }))).toBeNull()
    // 桌面端「获取歌曲信息」保存带平台前缀的 id
    expect(resolveNeteaseSyncId({ ...local, syncPayload: { matchedLyricSource: 'CLOUD_MUSIC', matchedSongId: 'netease:42' } })).toBe(42)
    expect(resolveNeteaseSyncId({ ...local, syncPayload: { matchedLyricSource: 'CLOUD_MUSIC', matchedSongId: 'NetEase:43' } })).toBe(43)
    for (const matchedSongId of ['qq:42', 'netease:', 'netease:abc', 'bilibili:netease:42']) {
      expect(resolveNeteaseSyncId({ ...local, syncPayload: { matchedLyricSource: 'CLOUD_MUSIC', matchedSongId } })).toBeNull()
    }
    expect(resolveNeteaseSyncId(synced({ coverUrl: 'https://p1.music.126.net/cover.jpg' }))).toBe(11)
    expect(resolveNeteaseSyncId(synced({ originalCoverUrl: 'https://P1.MUSIC.126.NET/cover.jpg' }))).toBe(11)
    // 本地文件路径不是数字，只有封面也认不出网易云 id
    expect(resolveNeteaseSyncId({ ...local, syncPayload: { coverUrl: 'https://p1.music.126.net/cover.jpg' } })).toBeNull()
    expect(resolveNeteaseSyncId(synced({}))).toBeNull()
    expect(resolveNeteaseSyncId(track('qq:123'))).toBeNull()
  })

  it('keeps the original names for comparison and filters only unsupported rows', () => {
    const edited = track('netease:1', {
      title: 'Edited',
      artist: 'Edited artist',
      durationMs: 1234.6,
      syncPayload: { originalName: 'Original', originalArtist: 'Original artist' },
    })
    expect(toNeteaseSyncSong(edited)).toEqual({ neteaseId: 1, name: 'Original', artist: 'Original artist', durationMs: 1235 })
    const custom = track('/a.mp3', { durationMs: Number.NaN, syncPayload: { custom_name: 'Custom', custom_artist: 'Custom artist' } })
    expect(toNeteaseSyncSong(custom)).toEqual({ neteaseId: null, name: 'Custom', artist: 'Custom artist', durationMs: 0 })
    expect(toNeteaseSyncSong(track('netease:2', { durationMs: -5 }))).toEqual({ neteaseId: 2, name: 'song', artist: 'artist', durationMs: 0 })
    const duplicate = track('netease:1')
    expect(neteaseSyncCandidates([duplicate, track('/a.mp3'), duplicate])).toEqual([duplicate, duplicate])
  })

  it('collects only netease songs that are not playing a fallback source', () => {
    const loaded = (song: TrackInfo, audioInfo: { source?: string } | null) =>
      ({ audioInfo, trackKey: JSON.stringify([song.playlistKey ?? null, song.id]), loading: false })
    const playing = track('netease:5', { title: 'Now', syncPayload: { matchedLyricSource: 'CLOUD_MUSIC', matchedSongId: '9' } })
    expect(neteaseCollectionSong(playing, loaded(playing, { source: 'netease' }))).toEqual({ neteaseId: 5, name: 'Now', artist: 'artist', durationMs: 1000 })
    expect(neteaseCollectionSong(playing, loaded(playing, {}))?.neteaseId).toBe(5)
    expect(neteaseCollectionSong(playing, loaded(playing, { source: 'local' }))).toBeNull()
    expect(neteaseCollectionSong(playing, loaded(playing, { source: 'bilibili' }))).toBeNull()
    expect(neteaseCollectionSong(playing, loaded(playing, null))).toBeNull()
    expect(neteaseCollectionSong(null, loaded(playing, { source: 'netease' }))).toBeNull()
    const video = track('bilibili:BV1xx411c7mD')
    expect(neteaseCollectionSong(video, loaded(video, {}))).toBeNull()
    const invalid = track('netease:abc')
    expect(neteaseCollectionSong(invalid, loaded(invalid, {}))).toBeNull()
  })

  it('never borrows the audio of the previously loaded song for the selected one', () => {
    const removed = track('netease:5', { playlistKey: 'queue' })
    const next = track('netease:6', { playlistKey: 'queue' })
    // 删掉正在播放的 5 后选中项先换成 6，但装载的仍是 5 的网易云音频
    const stillLoaded = { audioInfo: { source: 'netease' }, trackKey: JSON.stringify(['queue', 'netease:5']), loading: false }
    expect(neteaseCollectionSong(removed, stillLoaded)?.neteaseId).toBe(5)
    expect(neteaseCollectionSong(next, stillLoaded)).toBeNull()
    // 同一首歌在别的歌单里是另一个条目
    expect(neteaseCollectionSong(track('netease:5', { playlistKey: 'other' }), stillLoaded)).toBeNull()
    expect(neteaseCollectionSong(next, { ...stillLoaded, trackKey: JSON.stringify(['queue', 'netease:6']), loading: true })).toBeNull()
    expect(neteaseCollectionSong(next, { ...stillLoaded, trackKey: null })).toBeNull()
  })

  it('tells a reload of the selected song apart from switching songs', () => {
    const playing = track('netease:5', { playlistKey: 'queue' })
    const loadedKey = JSON.stringify(['queue', 'netease:5'])
    // 断流重载：选中的仍是 5，只是音频在重新装载
    expect(isNeteasePlaybackPending(playing, { trackKey: loadedKey, loading: true })).toBe(true)
    expect(neteaseCollectionTargetId(playing)).toBe(5)
    expect(isNeteasePlaybackPending(playing, { trackKey: loadedKey, loading: false })).toBe(false)
    expect(isNeteasePlaybackPending(track('netease:6', { playlistKey: 'queue' }), { trackKey: loadedKey, loading: false })).toBe(true)
    expect(isNeteasePlaybackPending(null, { trackKey: loadedKey, loading: true })).toBe(false)
    expect(neteaseCollectionTargetId(track('bilibili:BV1xx411c7mD'))).toBeNull()
    expect(neteaseCollectionTargetId(null)).toBeNull()
  })

  it('shows a sync with nothing to sync as information rather than success', () => {
    expect(neteaseSyncResultTone(result())).toBe('success')
    expect(neteaseSyncResultTone(result({ added: 0, skippedExisting: 2, message: 'all_synced' }))).toBe('success')
    for (const message of ['no_supported_songs', 'empty_songs'] as const) {
      expect(neteaseSyncResultTone(result({ added: 0, supportedSongs: 0, message }))).toBe('info')
    }
    for (const message of ['compare_failed', 'login_required'] as const) {
      expect(neteaseSyncResultTone(result({ added: 0, message }))).toBe('error')
    }
    expect(neteaseSyncResultTone(result({ failed: 1 }))).toBe('error')
  })

  it('sends resolved songs to the backend and maps pending indexes back to tracks', async () => {
    const tracks = [track('netease:1'), track('/a.mp3'), track('netease:3')]
    invoke.mockResolvedValueOnce({ pending: [2, 0, 7] })
    const plan = await prepareNeteaseSyncPlan(tracks, null)
    expect(invoke).toHaveBeenLastCalledWith('prepare_netease_sync_plan', {
      targetPlaylistId: null,
      songs: tracks.map(item => toNeteaseSyncSong(item)),
    })
    expect(pendingSyncTracks(plan, tracks)).toEqual([tracks[2], tracks[0]])

    invoke.mockResolvedValueOnce(result())
    await syncTracksToNetease([tracks[0]], 91)
    expect(invoke).toHaveBeenLastCalledWith('sync_to_netease_playlist', {
      targetPlaylistId: 91,
      songs: [toNeteaseSyncSong(tracks[0])],
    })

    invoke.mockResolvedValueOnce([{ id: 91, name: 'Mine', trackCount: 2 }])
    expect(await fetchNeteaseSyncPlaylists()).toEqual([{ id: 91, name: 'Mine', trackCount: 2 }])
    expect(invoke).toHaveBeenLastCalledWith('get_netease_sync_playlists')
  })

  it('recognizes the login-required error', () => {
    expect(isNeteaseSyncLoginRequired(new Error('API error: NETEASE_SYNC_LOGIN_REQUIRED'))).toBe(true)
    expect(isNeteaseSyncLoginRequired('timeout')).toBe(false)
    expect(isNeteaseSyncLoginRequired(null)).toBe(false)
  })

  it('describes results with the target, counts, rejection reason and skipped songs', () => {
    expect(neteaseSyncResultText(result(), t)).toBe(
      'library.netease_sync_result:{"total":3,"added":2,"existing":0,"unsupported":1,"failed":0}',
    )
    expect(neteaseSyncResultText(result({ message: 'compare_failed' }), t, { targetName: 'Mine', unsupportedCount: 2 })).toBe(
      'library.netease_sync_target:{"name":"Mine"} library.netease_sync_compare_failed library.netease_sync_unsupported:{"count":2}',
    )
    expect(neteaseSyncResultText(result({ totalSongs: 0 }), t)).toBe('library.netease_sync_empty')
    expect(neteaseSyncResultText(result({ failed: 2, rejectedSongIds: [1, 2], rejectionMessage: 'no copyright' }), t)).toContain(
      'library.netease_sync_rejected:{"count":2,"reason":"no copyright"}',
    )
    expect(neteaseSyncResultText(result({ rejectionMessage: 'stale' }), t)).not.toContain('rejected')
    expect(neteaseSyncMessageText('login_required', t)).toBe('library.netease_sync_login_required')
    expect(neteaseSyncMessageText('all_synced', t)).toBe('library.netease_sync_all_synced')
  })

  it('reports a single-song collection as added, existing or failed', () => {
    expect(neteaseCollectionOutcome(result({ added: 1, skippedUnsupported: 0 }))).toBe('added')
    expect(neteaseCollectionOutcome(result({ added: 0, skippedUnsupported: 0, skippedExisting: 1 }))).toBe('existing')
    expect(neteaseCollectionOutcome(result({ added: 1, skippedUnsupported: 1 }))).toBe('failed')
    expect(neteaseCollectionOutcome(result({ added: 0, skippedUnsupported: 0, failed: 1 }))).toBe('failed')
    expect(neteaseCollectionOutcome(result({ added: 0, skippedUnsupported: 0 }))).toBe('failed')
  })
})
