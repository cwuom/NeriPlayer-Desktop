/**
 * Listen Together mapper 对齐回归
 * node scripts/test-listen-together-mapper.mjs
 */
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'
import { inlineServerImports, loadServerModules } from './server-module-loader.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

async function loadMapperModule() {
  const protocolPath = path.join(root, 'src/stores/listenTogether/protocol.ts')
  const mapperPath = path.join(root, 'src/stores/listenTogether/mapper.ts')
  const protocolSource = await readFile(protocolPath, 'utf8')
  const mapperSource = await readFile(mapperPath, 'utf8')

  const protocolCompiled = ts.transpileModule(protocolSource, {
    compilerOptions: {
      module: ts.ModuleKind.ES2022,
      target: ts.ScriptTarget.ES2022,
    },
  }).outputText
  const protocolUrl = `data:text/javascript;base64,${Buffer.from(protocolCompiled).toString('base64')}`
  const queueSource = await readFile(path.join(root, 'src/stores/listenTogether/queue.ts'), 'utf8')
  const queueCompiled = ts.transpileModule(queueSource, {
    compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
  }).outputText
  const queueUrl = `data:text/javascript;base64,${Buffer.from(queueCompiled).toString('base64')}`
  const streamQualitySource = await readFile(path.join(root, 'src/stores/listenTogether/streamQuality.ts'), 'utf8')
  const streamQualityCompiled = ts.transpileModule(streamQualitySource.replace("from './protocol'", `from '${protocolUrl}'`), {
    compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
  }).outputText
  const streamQualityUrl = `data:text/javascript;base64,${Buffer.from(streamQualityCompiled).toString('base64')}`
  const streamTrustCompiled = ts.transpileModule(await readFile(path.join(root, 'src/modules/playback/streamTrust.ts'), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
  }).outputText
  const streamTrustUrl = `data:text/javascript;base64,${Buffer.from(streamTrustCompiled).toString('base64')}`
  const compiled = ts.transpileModule(inlineServerImports(mapperSource).replace(
    "from './protocol'", `from '${protocolUrl}'`,
  ).replace("from './queue'", `from '${queueUrl}'`)
    .replace("from './streamQuality'", `from '${streamQualityUrl}'`)
    .replace("from '@/modules/playback/streamTrust'", `from '${streamTrustUrl}'`), {
    compilerOptions: {
      module: ts.ModuleKind.ES2022,
      target: ts.ScriptTarget.ES2022,
    },
  }).outputText
  const moduleUrl = `data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`
  return {
    ...await import(moduleUrl), ...await import(queueUrl), ...await import(streamQualityUrl), ...await import(streamTrustUrl),
  }
}

async function loadProtocolModule() {
  const protocolPath = path.join(root, 'src/stores/listenTogether/protocol.ts')
  const protocolSource = await readFile(protocolPath, 'utf8')
  const compiled = ts.transpileModule(protocolSource, {
    compilerOptions: {
      module: ts.ModuleKind.ES2022,
      target: ts.ScriptTarget.ES2022,
    },
  }).outputText
  const moduleUrl = `data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`
  return import(moduleUrl)
}

const {
  buildStableKey,
  trackInfoToLtTrack,
  ltTrackToTrackInfo,
  toShareableQueueSnapshot,
  isTrustedInboundStreamUrl,
  trustedInboundStreamUrls,
  hasSameLtTrackSequence,
  getLtQueueReference,
  buildListenTogetherQueueMutationPlan,
  decorateLtStreamUrl,
  hasLtStreamQuality,
  ltStreamQuality,
  orderLtStreamUrlsForPreference,
  neteaseShareQualityGroups,
  biliShareQualityOrder,
} = await loadMapperModule()

const {
  normalizeLtHttpBaseUrl,
  normalizeLtInviteBaseUrl,
  normalizeLtJoinSecret,
  resolveLtJoinSecret,
} = await loadProtocolModule()

async function loadArtistNavigationModule() {
  const evaluate = (source, dependencies = {}) => {
    const compiled = ts.transpileModule(source, {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
    }).outputText
    const exports = {}
    new Function('require', 'exports', compiled)(name => {
      assert.ok(name in dependencies, `unexpected artist dependency ${name}`)
      return dependencies[name]
    }, exports)
    return exports
  }
  const playbackSource = await readFile(path.join(root, 'src/modules/playback/playbackSource.ts'), 'utf8')
  const parsed = ts.createSourceFile('playbackSource.ts', playbackSource, ts.ScriptTarget.ES2022, true)
  const remoteKinds = parsed.statements.find(node => ts.isVariableStatement(node)
    && node.declarationList.declarations.some(declaration => declaration.name.getText(parsed) === 'REMOTE_SOURCE_KINDS'))
  assert.ok(remoteKinds)
  const functions = ['getPlaybackSourceKind', 'syncPayloadString'].map(name => {
    const declaration = parsed.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === name)
    assert.ok(declaration)
    return declaration.getText(parsed)
  }).join('\n')
  return evaluate(await readFile(path.join(root, 'src/modules/library/artistTrackNavigation.ts'), 'utf8'), {
    '@tauri-apps/api/core': { invoke: async () => { throw new Error('artist mapping does not request network data') } },
    '@/modules/playback/playbackSource': evaluate(`${remoteKinds.getText(parsed)}\n${functions}`),
    '@/modules/playback/biliVideoSkip': evaluate(await readFile(path.join(root, 'src/modules/playback/biliVideoSkip.ts'), 'utf8')),
    '@/utils/trackCover': evaluate(await readFile(path.join(root, 'src/utils/trackCover.ts'), 'utf8'), loadServerModules()),
    ...loadServerModules(),
  })
}
const { artistSearchRoute, artistNavigationTargetKey } = await loadArtistNavigationModule()

{
  const hostTrack = {
    id: 'bilibili:12345', title: '片段', artist: '匹配歌手', album: 'Bilibili', durationMs: 2000,
    coverUrl: '', audioUrl: '', source: 'bilibili',
    syncPayload: { channelId: 'bilibili', audioId: '12345', customArtist: '匹配歌手', originalArtist: '视频作者' },
  }
  const dto = JSON.parse(JSON.stringify(trackInfoToLtTrack(hostTrack)))
  assert.equal(dto.artist, '匹配歌手')
  assert.equal('customArtist' in dto, false)
  assert.equal('originalArtist' in dto, false)
  assert.equal('listenTogetherDisplayArtist' in dto, false)
  const listener = ltTrackToTrackInfo(dto)
  assert.equal(listener.syncPayload.listenTogetherDisplayArtist, '匹配歌手', 'legacy DTOs must retain the room display name as local navigation provenance')
  assert.deepEqual(artistSearchRoute(listener, '视频作者'), {
    name: 'explore', query: { q: '匹配歌手', platform: 'netease', kind: 'artists' },
  }, 'a room display artist that differs from the resolved uploader must search the displayed artist')
  assert.equal(artistSearchRoute(listener, ' 匹配歌手 '), null, 'an unchanged room uploader must retain its exact platform link')
  assert.equal(artistSearchRoute(listener), null, 'the room name alone cannot prove that the artist was overridden')
  assert.equal(artistSearchRoute(listener, ''), null, 'an absent uploader name cannot distinguish display metadata')
  assert.equal(artistSearchRoute({ ...listener, syncPayload: { ...listener.syncPayload, listenTogetherDisplayArtist: '旧显示歌手' } }, '视频作者'), null)
  const withoutRoomProvenance = { ...listener, syncPayload: { channelId: 'bilibili', audioId: '12345' } }
  assert.equal(artistSearchRoute(withoutRoomProvenance, '视频作者'), null, 'non-room tracks keep their existing navigation semantics')
  assert.notEqual(artistNavigationTargetKey(listener), artistNavigationTargetKey(withoutRoomProvenance), 'a change in room display provenance invalidates an in-flight target')
  assert.equal(trackInfoToLtTrack(listener).stableKey, dto.stableKey)
  assert.equal('listenTogetherDisplayArtist' in JSON.parse(JSON.stringify(trackInfoToLtTrack(listener))), false, 'local navigation provenance must never extend the room wire schema')
}

assert.equal(
  normalizeLtHttpBaseUrl(' https://listen.example/room/ '),
  'https://listen.example/room',
)
assert.equal(normalizeLtInviteBaseUrl('https://listen.example/room/'), 'https://listen.example/room')
assert.equal(normalizeLtInviteBaseUrl('http://listen.example'), null)
assert.equal(normalizeLtInviteBaseUrl('https://listen.example?token=secret'), null)
assert.equal(normalizeLtInviteBaseUrl('javascript:alert(1)'), null)
assert.equal(normalizeLtJoinSecret(' invite-secret '), 'invite-secret')
assert.equal(normalizeLtJoinSecret('x'.repeat(257)), undefined)
assert.equal(resolveLtJoinSecret(undefined, 'invite-secret'), 'invite-secret')
assert.equal(resolveLtJoinSecret('response-secret', 'invite-secret'), 'response-secret')

// buildStableKey: 对齐 Android buildStableTrackKey
assert.equal(buildStableKey('netease', '123'), 'netease:123')
assert.equal(buildStableKey('bilibili', 'BV1', '999'), 'bilibili:BV1:999')
assert.equal(buildStableKey('bilibili', 'BV1'), 'bilibili:BV1')
assert.equal(buildStableKey('youtubeMusic', 'vid'), 'youtubeMusic:vid')
assert.equal(
  buildStableKey('youtubeMusic', 'vid', undefined, 'PL123'),
  'youtubeMusic:vid:PL123',
)
assert.equal(hasSameLtTrackSequence([{ stableKey: 'youtubeMusic:vid:A' }],
  [{ stableKey: 'youtubeMusic:vid:B' }]), false)
assert.equal(hasSameLtTrackSequence([{ stableKey: 'a' }, { stableKey: 'b' }],
  [{ stableKey: 'b' }, { stableKey: 'a' }]), false)
assert.equal(hasSameLtTrackSequence([{ stableKey: 'a' }, { stableKey: 'a' }],
  [{ stableKey: 'a' }, { stableKey: 'a' }]), true)

// 入站直链必须同时满足协议和来源 CDN 白名单
assert.equal(isTrustedInboundStreamUrl('https://m801.music.126.net/song.mp3', 'netease'), true)
assert.equal(isTrustedInboundStreamUrl('https://example.test/song.mp3', 'netease'), false)
assert.equal(isTrustedInboundStreamUrl('file:///tmp/song.mp3', 'netease'), false)
assert.equal(isTrustedInboundStreamUrl('https://rr1.googlevideo.com/videoplayback?id=1', 'youtubeMusic'), true)
assert.equal(isTrustedInboundStreamUrl('https://rr1.googlevideo.com/videoplayback?id=1', 'qqMusic'), false)
assert.equal(isTrustedInboundStreamUrl('https://audio.mountaintoys.cn/a', 'bilibili'), true)
assert.equal(isTrustedInboundStreamUrl('https://evil-music.126.net/a', 'netease'), false)
assert.equal(isTrustedInboundStreamUrl('https://music.126.net.evil.test/a', 'netease'), false)

// 多候选数组优先，旧单链接补尾，按平台限制去重并复用白名单
{
  const primary = 'https://m801.music.126.net/a'
  const backup = 'https://m802.music.126.net/b'
  const legacy = 'https://m803.music.126.net/c'
  assert.deepEqual(trustedInboundStreamUrls('netease', [
    'file:///private.mp3', ` ${primary} `, primary, backup,
  ], legacy), [primary, backup, legacy])
  assert.equal(trustedInboundStreamUrls('netease', [primary, backup, legacy,
    'https://m804.music.126.net/d']).length, 3)
  assert.equal(trustedInboundStreamUrls('bilibili', [
    'https://a.bilivideo.com/a', 'https://b.bilivideo.cn/b', 'https://c.mountaintoys.cn/c',
  ]).length, 2)
  assert.equal(trustedInboundStreamUrls('youtubeMusic', [
    'https://a.googlevideo.com/a', 'https://b.googlevideo.com/b',
  ]).length, 1)
  const received = ltTrackToTrackInfo({
    stableKey: 'netease:42', channelId: 'netease', audioId: '42', name: 'Song',
    artist: 'Artist', durationMs: 1000, streamUrl: 'https://evil.test/song',
    streamUrls: [primary, backup],
  })
  assert.equal(received.audioUrl, primary)
  assert.deepEqual(received.syncPayload.streamUrls, [primary, backup])
}

// netease 往返
{
  const track = {
    id: 'netease:42',
    title: 'Song',
    artist: 'Artist',
    album: 'Album',
    durationMs: 1000,
    coverUrl: 'https://cover',
    audioUrl: '',
    source: 'netease',
  }
  const lt = trackInfoToLtTrack(track)
  assert.equal(lt.channelId, 'netease')
  assert.equal(lt.audioId, '42')
  assert.equal(lt.stableKey, 'netease:42')
  const back = ltTrackToTrackInfo(lt)
  assert.equal(back.id, 'netease:42')
  assert.equal(back.source, 'netease')
}

// bilibili subAudioId 从 album 提取
{
  const track = {
    id: 'bilibili:BV1xx',
    title: 'Bili',
    artist: 'UP',
    album: 'Bilibili|888',
    durationMs: 2000,
    coverUrl: '',
    audioUrl: '',
    source: 'bilibili',
  }
  const lt = trackInfoToLtTrack(track)
  assert.equal(lt.channelId, 'bilibili')
  assert.equal(lt.audioId, 'BV1xx')
  assert.equal(lt.subAudioId, '888')
  assert.equal(lt.stableKey, 'bilibili:BV1xx:888')
  const back = ltTrackToTrackInfo(lt)
  assert.equal(back.id, 'bilibili:BV1xx:888')
  assert.equal(back.album, 'Bilibili|888')
}

// 三段 album 只提取 CID，保留显式分 P 和数字 AV 身份
{
  const base = {
    id: 'bilibili:BV1xx', title: 'Bili', artist: 'UP', album: 'Bilibili|888|BV1xx',
    durationMs: 2000, coverUrl: '', audioUrl: '', source: 'bilibili',
  }
  const legacy = trackInfoToLtTrack(base)
  assert.equal(legacy.subAudioId, '888', 'a stored BV suffix is not part of the CID')
  assert.equal(legacy.stableKey, 'bilibili:BV1xx:888')
  const explicit = trackInfoToLtTrack({ ...base, syncPayload: { channelId: 'bilibili', audioId: 'BV1xx', subAudioId: '777' } })
  assert.equal(explicit.subAudioId, '777', 'an explicit room part retains priority over the album')
  assert.equal(explicit.stableKey, 'bilibili:BV1xx:777')
  const numeric = trackInfoToLtTrack({ ...base, id: 'bilibili:12345', syncPayload: { channelId: 'bilibili', audioId: '12345' } })
  assert.equal(numeric.audioId, '12345')
  assert.equal(numeric.stableKey, 'bilibili:12345:888')
  assert.notEqual(explicit.stableKey, legacy.stableKey, 'different Bilibili parts remain different room tracks')
}

// 桌面分 P 后缀只用于本地身份，协议仍发送父视频和独立 CID
{
  const base = { id: 'bilibili:BV1parts:111', title: 'P1', artist: 'UP', album: 'Bilibili|111|BV1parts', durationMs: 1000, coverUrl: '', audioUrl: '', source: 'bilibili' }
  const legacy = trackInfoToLtTrack(base)
  assert.equal(legacy.audioId, 'BV1parts')
  assert.equal(legacy.subAudioId, '111')
  const suffixOnly = trackInfoToLtTrack({ ...base, album: '' })
  assert.equal(suffixOnly.audioId, 'BV1parts')
  assert.equal(suffixOnly.subAudioId, undefined, 'legacy page-index suffixes cannot become CIDs')
  const authoritative = trackInfoToLtTrack({ ...base, syncPayload: { channelId: 'bilibili', audioId: '123456', subAudioId: '222' } })
  assert.equal(authoritative.audioId, '123456')
  assert.equal(authoritative.subAudioId, '222')
  const incoming = ltTrackToTrackInfo({ ...authoritative, album: 'Bilibili|222|BV1parts' })
  assert.equal(incoming.id, 'bilibili:123456:222')
  assert.equal(incoming.album, 'Bilibili|222|BV1parts')
  assert.equal(incoming.syncPayload.audioId, '123456')
  assert.equal(incoming.syncPayload.subAudioId, '222')
  assert.equal(trackInfoToLtTrack(incoming).stableKey, 'bilibili:123456:222')
  const another = ltTrackToTrackInfo({ ...authoritative, subAudioId: '333' })
  assert.notEqual(another.id, incoming.id)
}

// YouTube: playlistContext 进入 stableKey, mediaUri 回填
{
  const track = {
    id: 'youtube:abc',
    title: 'YT',
    artist: 'Chan',
    album: '',
    durationMs: 3000,
    coverUrl: '',
    audioUrl: '',
    source: 'youtube',
    syncPayload: {
      channelId: 'youtube_music',
      audioId: 'abc',
      mediaUri: 'ytmusic://video/abc?playlistId=RDEM',
      playlistContextId: 'RDEM',
    },
  }
  const lt = trackInfoToLtTrack(track)
  assert.equal(lt.channelId, 'youtubeMusic')
  assert.equal(lt.audioId, 'abc')
  assert.equal(lt.playlistContextId, 'RDEM')
  assert.equal(lt.stableKey, 'youtubeMusic:abc:RDEM')
  assert.equal(lt.mediaUri, 'ytmusic://video/abc?playlistId=RDEM')

  const back = ltTrackToTrackInfo(lt)
  assert.equal(back.id, 'youtube:abc')
  assert.equal(back.source, 'youtube')
  assert.equal(back.syncPayload?.playlistContextId, 'RDEM')
  assert.equal(back.syncPayload?.mediaUri, 'ytmusic://video/abc?playlistId=RDEM')
}

// 默认 shareable 快照排除 local
{
  const { queue, resolvedIndex } = toShareableQueueSnapshot(
    [
      {
        id: 'netease:1',
        title: 'A',
        artist: 'a',
        album: '',
        durationMs: 1,
        coverUrl: '',
        audioUrl: '',
      },
      {
        id: 'local:x',
        title: 'Local',
        artist: 'l',
        album: '',
        durationMs: 1,
        coverUrl: '',
        audioUrl: '/tmp/a.mp3',
      },
      {
        id: 'netease:2',
        title: 'B',
        artist: 'b',
        album: '',
        durationMs: 1,
        coverUrl: '',
        audioUrl: '',
      },
    ],
    2,
  )
  assert.deepEqual(
    queue.map((t) => t.stableKey),
    ['netease:1', 'netease:2'],
  )
  assert.equal(resolvedIndex, 1)
}

// QQ Music 没有 Android 频道，不能进入跨端共享队列；当前曲被过滤时不回退首项
{
  const { queue, resolvedIndex } = toShareableQueueSnapshot([
    {
      id: 'qq:mid', title: 'QQ', artist: 'Artist', album: '', durationMs: 1,
      coverUrl: '', audioUrl: '',
    },
    {
      id: 'netease:ok', title: 'Netease', artist: 'Artist', album: '', durationMs: 1,
      coverUrl: '', audioUrl: '',
    },
  ], 0)
  assert.deepEqual(queue.map(t => t.stableKey), ['netease:ok'])
  assert.equal(resolvedIndex, -1)
}

// 本地当前曲被排除时同样没有有效共享索引
{
  const { queue, resolvedIndex } = toShareableQueueSnapshot([
    {
      id: 'netease:ok', title: 'Netease', artist: 'Artist', album: '', durationMs: 1,
      coverUrl: '', audioUrl: '',
    },
    {
      id: 'local:private', title: 'Local', artist: 'Artist', album: '', durationMs: 1,
      coverUrl: '', audioUrl: '/tmp/private.mp3',
    },
  ], 1)
  assert.deepEqual(queue.map(t => t.stableKey), ['netease:ok'])
  assert.equal(resolvedIndex, -1)
}

// 自建服务器的歌别人放不了，云端房间不收；映射结果里也不能带服务器地址
{
  const song = {
    id: 'subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', title: 'Server', artist: 'Artist', album: '', durationMs: 1,
    coverUrl: 'https://nas.test/rest/getCoverArt.view?id=1&size=600', audioUrl: '', source: 'subsonic',
    syncPayload: { mediaUri: 'neri-server://11111111-1111-4111-8111-111111111111/song/QWJD' },
  }
  const mapped = trackInfoToLtTrack(song)
  assert.equal(mapped.channelId, 'subsonic')
  assert.equal(mapped.audioId, 'v1:11111111-1111-4111-8111-111111111111:QWJD')
  assert.equal(mapped.coverUrl, undefined)
  assert.equal(mapped.mediaUri, undefined)
  const { queue, resolvedIndex } = toShareableQueueSnapshot([
    { ...song, id: 'netease:ok', source: 'netease', syncPayload: undefined }, song,
  ], 1, false, null, true)
  assert.deepEqual(queue.map(t => t.stableKey), ['netease:ok'])
  assert.equal(resolvedIndex, -1)
}

// 重复歌曲必须保留当前 occurrence，过滤不共享歌曲后仍按原队列顺序定位
{
  const song = id => ({ id, title: id, artist: 'Artist', album: '', durationMs: 1,
    coverUrl: '', audioUrl: '' })
  const queue = [song('netease:dup'), song('local:x'), song('qq:y'), song('netease:dup')]
  const primary = 'https://m801.music.126.net/a'
  const backup = 'https://m802.music.126.net/b'
  const snapshot = toShareableQueueSnapshot(queue, 3, true, primary, false, [primary, backup])
  assert.equal(snapshot.resolvedIndex, 1)
  assert.equal(snapshot.queue[0].streamUrl, undefined)
  assert.deepEqual(snapshot.queue[0].streamUrls, [])
  assert.deepEqual(snapshot.queue[1].streamUrls, [primary, backup])
  const hidden = toShareableQueueSnapshot(queue, 3, false, primary, false, [primary, backup])
  assert.ok(hidden.queue.every(track => !track.streamUrl && track.streamUrls.length === 0))

  const large = Array.from({ length: 2200 }, () => song('netease:dup'))
  const bounded = toShareableQueueSnapshot(large, 2100)
  assert.equal(bounded.queue.length, 2000)
  assert.equal(bounded.resolvedIndex, 1900)
  assert.equal(toShareableQueueSnapshot([song('local:x'), ...large], 0).resolvedIndex, -1)
}

// 已导入房间的同名重复项重建映射后仍保留各自基准引用
{
  const local = occurrence => ({
    id: 'netease:dup', title: 'same', artist: 'same', album: '', durationMs: 1,
    coverUrl: '', audioUrl: '', playlistKey: JSON.stringify({ stableKey: 'netease:dup', occurrence }),
  })
  const base = [trackInfoToLtTrack(local(0)), trackInfoToLtTrack(local(1))]
  for (const retained of [0, 1]) {
    const target = [trackInfoToLtTrack(local(retained))]
    const plan = buildListenTogetherQueueMutationPlan({ version: 7, queue: base }, target, 0)
    assert.deepEqual(plan.mutation.operations, [{ type: 'remove', target: {
      stableKey: 'netease:dup', occurrence: 1 - retained,
    } }])
    assert.deepEqual(getLtQueueReference(target[0]), { stableKey: 'netease:dup', occurrence: retained })
    assert.equal(JSON.stringify(target[0]).includes('occurrence'), false)
    assert.equal(JSON.stringify(target[0]).includes('playlistKey'), false)
  }
  for (const playlistKey of ['legacy-key', '{}', '{"stableKey":"wrong","occurrence":0}',
    '{"stableKey":"netease:dup","occurrence":-1}', '{"stableKey":"netease:dup","occurrence":0.5}']) {
    assert.equal(getLtQueueReference(trackInfoToLtTrack({ ...local(0), playlistKey })), undefined)
  }
}

// 共享直链音质标记与挑选：对齐 Android ListenTogetherQualityPolicy / PlayerManagerListenTogetherStreamExtensions
{
  const base = 'https://m701.music.126.net/a.flac'
  assert.equal(decorateLtStreamUrl(base, 'netease', 'Lossless'), `${base}#neriplayer-ltw-quality=netease:lossless`)
  assert.equal(decorateLtStreamUrl(`${base}#x=1`, 'netease', 'sky'), `${base}#x=1&neriplayer-ltw-quality=netease:sky`)
  assert.equal(decorateLtStreamUrl(`${base}#neriplayer-ltw-quality=netease:exhigh`, 'netease', 'sky'),
    `${base}#neriplayer-ltw-quality=netease:sky`, 'an existing tag is replaced')
  assert.equal(decorateLtStreamUrl(base, 'netease', 'ultra'), base, 'unknown qualities stay untagged')
  assert.equal(decorateLtStreamUrl(base, 'bilibili', 'high'), `${base}#neriplayer-ltw-quality=bili:high`)
  assert.equal(ltStreamQuality(`${base}#x=1&neriplayer-ltw-quality=bili:dolby`, 'bilibili'), 'dolby')
  assert.equal(ltStreamQuality(`${base}#neriplayer-ltw-quality=bili:dolby`, 'netease'), null, 'the source must match')
  assert.equal(hasLtStreamQuality(`${base}#neriplayer-ltw-quality=netease:hires`), true)
  assert.equal(hasLtStreamQuality(base), false)

  const tagged = quality => `https://m701.music.126.net/${quality}.flac#neriplayer-ltw-quality=netease:${quality}`
  const offered = [tagged('exhigh'), tagged('lossless'), tagged('sky'), 'https://m701.music.126.net/plain.mp3']
  const order = preferred => orderLtStreamUrlsForPreference(offered, 'netease', preferred)
    .map(url => ltStreamQuality(url, 'netease') ?? 'untagged')
  assert.deepEqual(order('lossless'), ['lossless', 'exhigh', 'sky', 'untagged'])
  assert.deepEqual(order('hires'), ['lossless', 'exhigh', 'sky', 'untagged'], 'equally close: the lower quality first')
  assert.deepEqual(order('standard'), ['exhigh', 'lossless', 'sky', 'untagged'])
  assert.deepEqual(order('jymaster'), ['sky', 'lossless', 'exhigh', 'untagged'])
  assert.deepEqual(orderLtStreamUrlsForPreference([tagged('sky'), tagged('sky').replace('#', '#a=1&')], 'netease', 'sky').length, 1,
    'the same address with different fragments is one candidate')

  assert.deepEqual(neteaseShareQualityGroups('lossless'), [['lossless'], ['exhigh', 'higher', 'standard'], ['sky']])
  assert.deepEqual(neteaseShareQualityGroups('exhigh'), [['exhigh', 'higher', 'standard'], ['lossless'], ['sky']])
  assert.deepEqual(neteaseShareQualityGroups('hires'), [['hires'], ['exhigh', 'higher', 'standard'], ['lossless']])
  assert.deepEqual(neteaseShareQualityGroups('bogus'), [['exhigh', 'higher', 'standard'], ['lossless'], ['sky']])

  assert.deepEqual(biliShareQualityOrder('high', new Set(['high', 'medium', 'lossless'])), ['high', 'lossless'])
  assert.deepEqual(biliShareQualityOrder('hires', new Set(['hires', 'high'])), ['hires', 'high'])
  assert.deepEqual(biliShareQualityOrder('high', new Set(['medium', 'low'])), ['medium', 'low'])
  assert.deepEqual(biliShareQualityOrder('dolby', new Set(['high'])), ['high'])

  // 听众：标了音质的直链按自己的偏好挑，没给偏好时保持房主的顺序
  const room = {
    channelId: 'netease', audioId: '1', name: 'Song', artist: 'A', album: '', durationMs: 1000,
    stableKey: 'netease:1', streamUrls: [tagged('exhigh'), tagged('lossless')],
  }
  assert.equal(ltTrackToTrackInfo(room, 'lossless').audioUrl, tagged('lossless'))
  assert.deepEqual(ltTrackToTrackInfo(room, 'lossless').syncPayload.streamUrls, [tagged('lossless'), tagged('exhigh')])
  assert.equal(ltTrackToTrackInfo(room).audioUrl, tagged('exhigh'))
}

console.log('test-listen-together-mapper: ok')
