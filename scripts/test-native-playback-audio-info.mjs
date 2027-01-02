import assert from 'node:assert/strict'
import { readdir, readFile } from 'node:fs/promises'
import * as vue from 'vue'
import * as pinia from 'pinia'
import ts from 'typescript'
import { loadAudioEffectsModel, loadListeningTuning } from './audio-effects-model-loader.mjs'
import { loadServerModules } from './server-module-loader.mjs'
import { loadSourceModules } from './source-module-loader.mjs'

const audioEffectsModel = await loadAudioEffectsModel()
const listeningTuning = await loadListeningTuning()

let sequence = 0
async function load(source, dependencies = {}) {
  const key = `__nativeAudioInfoTest${++sequence}`
  globalThis[key] = dependencies
  let compiled = ts.transpileModule(source.replaceAll('import.meta.env.DEV', 'false'), {
    compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
  }).outputText
  const parsed = ts.createSourceFile('test.mjs', compiled, ts.ScriptTarget.ES2022, true, ts.ScriptKind.JS)
  for (const node of [...parsed.statements].reverse()) {
    if (ts.isExportDeclaration(node) && node.moduleSpecifier && ts.isNamedExports(node.exportClause)) {
      const name = node.moduleSpecifier.text
      assert.ok(name in dependencies, `missing dependency ${name}`)
      const names = node.exportClause.elements.map(item => item.name.text).join(', ')
      const replacement = `const { ${names} } = deps[${JSON.stringify(name)}]; export { ${names} };`
      compiled = compiled.slice(0, node.getStart(parsed)) + replacement + compiled.slice(node.end)
      continue
    }
    if (!ts.isImportDeclaration(node)) continue
    const name = node.moduleSpecifier.text
    assert.ok(name in dependencies, `missing dependency ${name}`)
    const clause = node.importClause
    const assignments = []
    if (clause?.name) assignments.push(`const ${clause.name.text} = deps[${JSON.stringify(name)}].default`)
    if (clause?.namedBindings && ts.isNamedImports(clause.namedBindings)) {
      const names = clause.namedBindings.elements.map(item => item.propertyName ? `${item.propertyName.text}: ${item.name.text}` : item.name.text)
      assignments.push(`const { ${names.join(', ')} } = deps[${JSON.stringify(name)}]`)
    }
    compiled = compiled.slice(0, node.getStart(parsed)) + assignments.join(';\n') + compiled.slice(node.end)
  }
  try {
    return await import(`data:text/javascript;base64,${Buffer.from(`const deps = globalThis[${JSON.stringify(key)}];\n${compiled}`).toString('base64')}`)
  } finally { delete globalThis[key] }
}

const root = new URL('../src/', import.meta.url)
const source = await readFile(new URL('stores/player.ts', root), 'utf8')
// player store 拆成 player/ 下的切片；切片依赖 invoke 等运行时替身，每个 runtime 重新加载
const playerModuleSources = Object.fromEntries(await Promise.all((await readdir(new URL('stores/player/', root)))
  .filter(name => name.endsWith('.ts')).sort()
  .map(async name => [name.slice(0, -3), await readFile(new URL(`stores/player/${name}`, root), 'utf8')])))
const qualityLabelsText = await readFile(new URL('modules/playback/audioQualityLabels.ts', root), 'utf8')
const transition = await load(await readFile(new URL('modules/playback/playbackTransition.ts', root), 'utf8'))
const eqPresets = await load(await readFile(new URL('modules/audioEffects/eqPresets.ts', root), 'utf8'))
const settingsSource = await readFile(new URL('stores/settings.ts', root), 'utf8')
const settingsTree = ts.createSourceFile('settings.ts', settingsSource, ts.ScriptTarget.ES2022, true)
const soundNormalization = await load(settingsTree.statements.filter(node => ts.isFunctionDeclaration(node)
  && ['normalizePlaybackSpeed', 'normalizePlaybackPitch', 'normalizePlaybackParameter'].includes(node.name?.text))
  .map(node => node.getText(settingsTree)).join('\n'))
const sourceText = await readFile(new URL('modules/playback/playbackSource.ts', root), 'utf8')
const policy = await load(await readFile(new URL('modules/playback/playbackPolicy.ts', root), 'utf8'))
const request = await load(await readFile(new URL('modules/playback/playbackRequest.ts', root), 'utf8'))
const queue = await load(await readFile(new URL('modules/playback/playbackQueue.ts', root), 'utf8'))
const queueDisplayOrder = await load(await readFile(new URL('modules/playback/queueDisplayOrder.ts', root), 'utf8'))
const state = await load(await readFile(new URL('modules/playback/playerState.ts', root), 'utf8'))
const display = await load(await readFile(new URL('modules/playback/audioQualityDisplay.ts', root), 'utf8'))
const metadataText = await readFile(new URL('modules/playback/playbackAudioInfo.ts', root), 'utf8')
// 播放音频信息模块还导出输出格式订阅；这些用例不涉及，给个不触发的桩
const noEvents = { listen: async () => () => {} }
const playbackDislikesText = await readFile(new URL('stores/heartbeat/playbackDislikes.ts', root), 'utf8')
const trackModelText = await readFile(new URL('modules/playback/trackModel.ts', root), 'utf8')
const localInfoText = await readFile(new URL('modules/playback/localAudioInfo.ts', root), 'utf8')
const failure = await load(await readFile(new URL('modules/playback/playbackFailure.ts', root), 'utf8'), loadServerModules())
const longForm = await load(await readFile(new URL('modules/playback/longFormProgress.ts', root), 'utf8'))
const heartbeat = await load(await readFile(new URL('modules/playback/heartbeat.ts', root), 'utf8'), { './playbackQueue': queue })
const biliVideoSkip = await load(await readFile(new URL('modules/playback/biliVideoSkip.ts', root), 'utf8'))
const lyricOffsetKey = await load(await readFile(new URL('modules/lyrics/lyricOffsetKey.ts', root), 'utf8'), { '@/modules/playback/biliVideoSkip': biliVideoSkip })
const songPart = await load(await readFile(new URL('modules/bilibili/songPart.ts', root), 'utf8'), { '@/modules/playback/biliVideoSkip': biliVideoSkip })
const ltProtocol = await load(await readFile(new URL('stores/listenTogether/protocol.ts', root), 'utf8'))
const streamQuality = await load(await readFile(new URL('stores/listenTogether/streamQuality.ts', root), 'utf8'), { './protocol': ltProtocol })
const deferred = () => {
  let resolve, reject
  const promise = new Promise((yes, no) => { resolve = yes; reject = no })
  return { promise, resolve, reject }
}
const flush = async () => { for (let i = 0; i < 20; i++) { await Promise.resolve(); await vue.nextTick() } }
const track = id => ({ id: `netease:${id}`, source: 'netease', title: id, artist: 'Artist', album: 'Album', durationMs: 180000, coverUrl: '', audioUrl: '' })
const properties = { sampleRateHz: 96000, channelCount: 2, bitDepth: 24, codec: 'FLAC', bitrate: 2964 }
const visibility = { showAudioBitrate: true, showAudioFormat: true, showAudioChannels: true, showAudioSampleRate: true, showAudioBitDepth: true }

globalThis.localStorage = { getItem: () => null, setItem: () => {} }
globalThis.window = { setTimeout: () => 0 }
globalThis.requestAnimationFrame = () => 0

async function runtime(options = {}) {
  const calls = [], events = new Map(), metadata = []
  const invoke = async (command, args) => {
    calls.push({ command, args })
    if (options.commands?.[command]) return options.commands[command](args)
    if (command === 'get_playback_audio_info') {
      metadata.push(args)
      return options.metadata ? options.metadata(args) : properties
    }
    if (command === 'get_local_audio_info') return options.localInfo ? options.localInfo() : { format: 'FLAC', codec: 'FLAC', sampleRateHz: 44100, bitDepth: 16, channelCount: 2 }
    if (command === 'get_bili_video_skip_targets') return options.biliTargets ? options.biliTargets(args) : []
    if (command === 'get_netease_song_url') return options.resolve ? options.resolve(args) : {
      url: `https://audio.example/${args.songId}.flac`, bitrate: 2964000, format: 'flac', level: 'hires', duration_ms: 180000,
    }
    if (command === 'find_netease_local_sources') return [{ id: 'local:fallback', title: 'Fallback', artist: 'Artist', album: '', duration_ms: 180000, url: 'C:/Music/fallback.flac' }]
    if (command === 'play_cached_audio_candidates') return options.cached ? { durationMs: 180000, source: 'netease', qualityKey: 'hires' } : null
    if (command === 'has_cached_audio') return options.cached === true
    if (command === 'play_url_streaming' && options.streamingError) throw new Error('streaming unavailable')
    if (['play_url_streaming', 'play_url_fast', 'crossfade_url_streaming', 'play_file', 'crossfade_file'].includes(command)) return options.durationMs ?? 180000
    if (command === 'release_audio_file') return true
    return undefined
  }
  const core = { invoke }
  const serverModules = loadServerModules(core)
  // 没有装模组时的样子：都是真的模块，只是谁也没有接上
  const modModules = loadSourceModules([
    './mods/modAudio', '@/modules/playback/mods/modAudio', '@/modules/playback/mods/modDecisions',
    '@/modules/playback/mods/failureText',
    '@/modules/mods/source/cacheKey', '@/modules/mods/songRef', '@/modules/mods/hooks', '@/modules/mods/app/labels',
    '@/modules/mods/app/sameSong', '@/modules/lyrics/customInfo',
  ], { '@tauri-apps/api/core': core, '@/modules/playback/playbackFailure': failure }, '@/modules/playback/playbackSource')
  const playback = await load(sourceText, {
    ...serverModules,
    ...modModules,
    '@tauri-apps/api/core': core,
    './streamTrust': { trustedInboundStreamUrls: () => [] },
    '@/modules/playback/biliVideoSkip': biliVideoSkip,
    './playbackFailure': failure,
  })
  const localInfo = await load(localInfoText, { '@tauri-apps/api/core': core })
  const playbackInfo = await load(metadataText, { '@tauri-apps/api/core': core, '@tauri-apps/api/event': noEvents })
  const coverUrls = { getTrackCoverUrl: value => value.coverUrl || '' }
  const trackModel = await load(trackModelText, { './playbackSource': playback, '@/utils/trackCover': coverUrls })
  const settings = vue.reactive({
    audioEffects: audioEffectsModel.normalizeAudioEffectsSettings(undefined), vinylEffectEnabled: false,
    volume: 0.7, playbackSpeed: 1, playbackPitch: 1, loudnessGainMb: 0, equalizerEnabled: false, equalizerPresetId: 'flat', equalizerBands: [0, 0, 0, 0, 0],
    volumeBalance: 0, maxCacheSize: 1024, fadeIn: !!options.fadeIn, crossfade: !!options.crossfade, crossfadeNext: !!options.crossfade,
    crossfadeInDuration: 100, crossfadeOutDuration: 100, fadeInDuration: 100, fadeOutDuration: 100,
    neteaseQuality: 'hires', qqMusicQuality: 'high', biliQuality: 'high', youtubeQuality: 'high',
    neteaseAutoSourceSwitch: false, neteaseLocalSourceFallback: !!options.localFallback,
    rememberLongFormProgress: options.rememberLongForm !== false,
  })
  const pageWork = { running: 0 }
  const dependencies = {
    '@/modules/audioEffects/model': audioEffectsModel,
    '@/modules/audioEffects/listening': listeningTuning,
    vue, pinia, '@tauri-apps/api/core': core,
    '@tauri-apps/api/event': { listen: async (name, callback) => { events.set(name, callback); return () => events.delete(name) } },
    './lanTakeover': { lanTakeover: () => null, setLanTakeover() {} },
    '@/stores/player/lanTakeover': { lanTakeover: () => null },
    './player/lanTakeover': { lanTakeover: () => null, setLanTakeover() {} },
    './history': { useHistoryStore: () => options.history ?? { record: () => {}, rememberedPosition: () => 0, updateResumePosition() {} } },
    './toast': { useToastStore: () => ({ error: message => options.toasts?.push(message) }) },
    './settings': { ...soundNormalization, useSettingsStore: () => settings, MIN_MEDIA_CACHE_SIZE_MB: 128, MAX_MEDIA_CACHE_SIZE_MB: 16384 },
    './download': { useDownloadStore: () => ({ getDownloadedTrack: () => options.downloaded ? {
      filePath: 'C:/Music/download.flac', durationMs: 180000,
      ...(typeof options.downloaded === 'object' ? options.downloaded : {}),
    } : null }) },
    './listenTogether': { useListenTogetherStore: () => options.listenTogether ?? { isConnected: false } },
    './biliVideoSkip': { useBiliVideoSkipStore: () => ({ rules: options.biliRules ?? [] }) },
    '@/i18n': { default: { global: { t: key => key } } },
    ...serverModules,
    ...modModules,
    '@/modules/playback/playbackSource': playback,
    '@/modules/playback/biliVideoSkip': biliVideoSkip,
    '@/modules/playback/playbackFailure': failure,
    '@/modules/playback/playedQualityMemory': { rememberPlayedQuality() {}, recallPlayedQuality: async () => null },
    '@/modules/playback/youtubeSeekRefreshPolicy': { shouldRefreshUrlBeforeSeek: () => false, shouldRefreshUrlBeforeResume: () => false },
    '@/modules/playback/playbackPrefetch': {
      playbackPrefetchManager: { replacePlaybackDemand() {}, take: () => null, prefetchWindow() {}, prefetchNext() {} },
      genericUrlPrefetchTtlMs: () => 90_000,
    },
    '@/modules/playback/playbackPolicy': { ...policy, PlaybackStartupWatchdog: class { cancel() {} schedule() {} } },
    '@/modules/playback/playbackQueue': queue,
    '@/modules/bilibili/songPart': songPart,
    '@/modules/lyrics/lyricOffsetKey': lyricOffsetKey,
    '@/modules/playback/queueDisplayOrder': queueDisplayOrder,
    '@/modules/playback/longFormProgress': longForm,
    '@/stores/listenTogether/streamQuality': streamQuality,
    '@/stores/listenTogether/protocol': ltProtocol,
    '@/stores/listenTogether/mapper': { MAX_SHAREABLE_QUEUE_SIZE: 2000, trackInfoToLtTrack: track => ({ channelId: track.source }) },
    '@/modules/playback/playbackRequest': request,
    '@/modules/playback/playerState': state,
    '@/utils/logger': { createLogger: () => ({ info() {}, warn() {}, error() {} }) },
    '@/utils/compat/uuid': { randomUuid: () => crypto.randomUUID() },
    '@/modules/persistence/pageWork': {
      runPageWork: async work => {
        pageWork.running++
        try { return await work() } finally { pageWork.running-- }
      },
    },
    '@/utils/timeFormat': { formatTimeMs: value => String(value) },
    '@/utils/trackCover': coverUrls,
    '@/utils/logSanitizer': { summarizeLogError: String },
    '@/modules/playback/localAudioInfo': localInfo,
    '@/modules/playback/playbackAudioInfo': playbackInfo,
    '@/modules/playback/trackModel': trackModel,
    '@/modules/library/albumDisplay': { displayAlbum: album => album },
    '@/modules/persistence/userData': {
      LEGACY_PLAYER_STATE_KEY: 'neri:player-state',
      preloadedUserData: () => options.playbackState
        ? { playbackState: options.playbackState, trayRestore: options.trayRestore }
        : null,
      persistUserData: async () => undefined,
      finishLegacyPlayerStateCleanup: () => {},
    },
    '@/modules/playback/playbackTransition': transition,
    '@/modules/playback/heartbeat': heartbeat,
    '@/modules/library/neteaseHome': { parseNeteaseSong: () => null },
    '@/stores/auth': { useAuthStore: () => ({ netease: { loggedIn: false } }) },
    '@/modules/library/artistNavigation': { neteaseArtistsOfSong: () => [], neteaseNameOnlyArtistsOfSong: () => [] },
    '@/modules/netease/dislikedArtists': { countExhausted() {} },
    '@/modules/netease/dislikeRules': {
      DislikeRules: class { isEmpty = true; nextDeadline = () => null; blockedKeys = () => new Set() },
      entryKey: String, songDislikeKeys: () => ({}), filterDisliked: () => ({ accepted: [], rejected: [], released: new Map() }),
    },
    '@/stores/heartbeat/dislikes': { useDislikesStore: () => ({ entries: [], rules: { blockedKeys: () => new Set(), nextDeadline: () => null } }) },
    '@/stores/heartbeat/dislikeOutcome': { recordDislikeOutcome: async () => {} },
    '@/modules/audioEffects/eqPresets': eqPresets,
  }
  // 切片按别名引用其它 store，指向同一组替身
  for (const name of ['history', 'toast', 'settings', 'download', 'listenTogether']) {
    dependencies[`@/stores/${name}`] = dependencies[`./${name}`]
  }
  Object.assign(dependencies, loadSourceModules(['@/stores/mods/app/gates', './mods/app/gates'], dependencies, '@/stores/player'))
  dependencies['@/modules/playback/audioQualityLabels'] = await load(qualityLabelsText, { './playbackSource': playback })
  dependencies['@/stores/heartbeat/playbackDislikes'] = dependencies['./heartbeat/playbackDislikes'] = await load(playbackDislikesText, dependencies)
  // trace 被其它切片引用，先加载；切片之间用 ./name，player.ts 用 ./player/name
  for (const name of ['trace', ...Object.keys(playerModuleSources).filter(name => name !== 'trace')]) {
    dependencies[`./player/${name}`] = dependencies[`./${name}`] = await load(playerModuleSources[name], dependencies)
  }
  const loaded = await load(source, dependencies)
  pinia.setActivePinia(pinia.createPinia())
  return { store: loaded.usePlayerStore(), calls, metadata, events, pageWork }
}

let failures = 0
async function run(name, test) {
  try { await test(); console.log(`ok - ${name}`) }
  catch (error) { failures++; console.error(`not ok - ${name}\n${error.stack.replace(/data:text\/javascript;base64,[A-Za-z0-9+/=]+/g, 'production-module')}`) }
}

await run('real online resolver without decoder parameters gains native IPC properties and display labels', async () => {
  const pending = deferred(), r = await runtime({ metadata: () => pending.promise })
  await r.store.play(track('101'))
  assert.equal(r.store.isPlaying, true, 'metadata must not block playback startup')
  assert.equal(r.store.audioInfo.sampleRateHz, undefined, 'the real URL resolver does not invent decoded parameters')
  assert.equal(r.metadata.length, 1, 'successful playback must query the active decoder')
  const generation = r.calls.find(call => call.command === 'play_url_streaming').args.requestGeneration
  assert.deepEqual(r.metadata[0], { requestGeneration: generation })
  pending.resolve(properties); await flush()
  assert.equal(r.store.audioInfo.qualityKey, 'hires')
  assert.equal(r.store.audioInfo.source, 'netease')
  assert.ok(r.store.audioInfo.qualityOptions.length > 0)
  assert.deepEqual(display.actualAudioParameterLabels(r.store.audioInfo, visibility), ['2964 kbps', 'FLAC', '2 ch', '96 kHz', '24 bit'])
})

await run('a stream rejected with 403 is handed back even when the temp-file fallback then times out', async () => {
  const rejected = 'https://rr1---sn.googlevideo.com/videoplayback?c=WEB_REMIX&pot=rejected'
  const fresh = 'https://rr1---sn.googlevideo.com/videoplayback?c=VISIONOS'
  const resolves = []
  const r = await runtime({
    commands: {
      get_youtube_audio_url: args => {
        resolves.push(args)
        return [{ url: resolves.length === 1 ? rejected : fresh, bitrate: 128_000, mime_type: 'audio/mp4', stream_type: 'direct' }]
      },
      play_url_streaming: args => {
        if (args.url === rejected) throw new Error('remote range request forbidden: 403 Forbidden')
        return 180000
      },
      play_url_fast: () => { throw new Error('Timed out waiting for decoded audio') },
    },
  })
  await r.store.play({ ...track('yt'), id: 'youtube:rejected-fallback', source: 'youtube' })
  await flush()
  assert.equal(resolves.length, 2)
  // 退回整文件播放超时不能盖掉 403：强制重新解析时要把被拒的直链交回后端
  assert.equal(resolves[1].rejectedStreamUrl, rejected)
  assert.equal(resolves[1].forceRefresh, true)
  assert.equal(r.store.isPlaying, true)
})

await run('the position event advances the loaded track when the standalone EOF event is missed', async () => {
  const r = await runtime()
  const first = track('101')
  const second = track('102')
  r.store.playAll([first, second])
  await flush()
  assert.equal(r.store.currentTrack.id, first.id)
  const generation = r.calls.find(call => call.command === 'play_url_streaming').args.requestGeneration
  const position = { requestGeneration: generation, positionMs: 180000, durationMs: 180000, isPlaying: false }
  const report = r.events.get('player:position')

  report({ payload: { ...position, endedTransition: 1, requestGeneration: generation - 1 } })
  report({ payload: { ...position, endedTransition: null } })
  await flush()
  assert.equal(r.store.currentTrack.id, first.id)

  report({ payload: { ...position, endedTransition: 1 } })
  report({ payload: { ...position, endedTransition: 1 } })
  r.events.get('player:track-ended')({ payload: { ...position, endedTransition: 1 } })
  await flush()
  assert.equal(r.store.currentTrack.id, second.id)
  assert.equal(r.calls.filter(call => call.command === 'play_url_streaming').length, 2)
  assert.equal(r.store.nativeTrackEndCount, 1)
})

await run('pause and resume keep the page until the native side has committed the new state', async () => {
  for (const fadeIn of [true, false]) {
    const gates = {}
    const commands = Object.fromEntries(['pause', 'resume', 'pause_with_fade', 'resume_with_fade']
      .map(command => [command, () => (gates[command] = deferred()).promise]))
    const r = await runtime({ fadeIn, commands })
    await r.store.play(track('101'))
    await flush()
    const steps = [['pause', 'pause'], ['resume', 'resume'], ['togglePlayPause', 'pause'], ['togglePlayPause', 'resume']]
    for (const [action, kind] of steps) {
      const command = fadeIn ? `${kind}_with_fade` : kind
      const done = r.store[action]()
      await flush()
      assert.deepEqual(r.calls.at(-1).command, command)
      if (fadeIn) assert.deepEqual(r.calls.at(-1).args, { durationMs: 100 })
      assert.equal(r.store.isPlaying, kind === 'resume', `${action} must update the interface at once`)
      assert.equal(r.pageWork.running, 1, `${action} must hold the page while ${command} is pending`)
      gates[command].resolve()
      await done
      assert.equal(r.pageWork.running, 0)
    }
  }
})

await run('a seek keeps the page until it lands, rolls back or recovers from a refused range', async () => {
  const gates = { seek: deferred(), load: null, state: deferred() }
  const r = await runtime({
    commands: {
      seek: () => gates.seek.promise,
      get_player_state: () => gates.state.promise,
      play_url_streaming: () => gates.load ? gates.load.promise : 180000,
    },
  })
  await r.store.play(track('101'))
  await flush()

  await r.store.seekTo(60000)
  assert.equal(r.pageWork.running, 1, 'a pending seek must hold the page')
  gates.seek.resolve(); await flush()
  assert.equal(r.pageWork.running, 0)

  gates.seek = deferred()
  await r.store.seekTo(90000)
  gates.seek.reject(new Error('decoder failed')); await flush()
  assert.equal(r.pageWork.running, 1, 'the rollback still needs the page')
  gates.state.resolve({ is_playing: true, position_ms: 60000, duration_ms: 180000 }); await flush()
  assert.equal(r.pageWork.running, 0)
  assert.equal(r.store.positionMs, 60000)

  gates.seek = deferred(); gates.load = deferred()
  await r.store.seekTo(120000)
  const loads = () => r.calls.filter(call => call.command === 'play_url_streaming').length
  const before = loads()
  gates.seek.reject(new Error('remote range request forbidden: 403')); await flush()
  assert.equal(r.store.isLoadingAudio, true, 'the loading flag takes over from the seek')
  assert.equal(loads(), before + 1)
  gates.load.resolve(180000); await flush()
  assert.equal(r.store.isLoadingAudio, false)
  assert.equal(r.pageWork.running, 0)
})

await run('a queued EOF report cannot advance the track while an earlier seek is pending', async () => {
  const r = await runtime()
  const first = track('101')
  r.store.playAll([first, track('102')])
  await flush()
  const generation = r.calls.find(call => call.command === 'play_url_streaming').args.requestGeneration
  await r.store.seekTo(1000)
  const payload = { requestGeneration: generation, positionMs: 180000, durationMs: 180000, endedTransition: 1 }
  r.events.get('player:position')({ payload })
  r.events.get('player:track-ended')({ payload })
  await flush()
  assert.equal(r.store.currentTrack.id, first.id)
  assert.equal(r.store.nativeTrackEndCount, 0)
})

await run('a repeated native EOF is counted once even when the playback request does not change', async () => {
  const r = await runtime()
  const first = track('101')
  r.store.playAll([first])
  await flush()
  await r.store.toggleShuffle()
  const generation = r.calls.find(call => call.command === 'play_url_streaming').args.requestGeneration
  const payload = { requestGeneration: generation, positionMs: 180000, durationMs: 180000, endedTransition: 1 }
  r.events.get('player:track-ended')({ payload })
  r.events.get('player:position')({ payload })
  await flush()
  // Issue #99：随机池耗尽时曾停在「播放中」，界面一直显示 ⏸
  assert.equal(r.store.isPlaying, false, 'the exhausted shuffle queue stops instead of staying marked as playing')
  assert.equal(r.calls.filter(call => call.command === 'play_url_streaming').length, 1)
  assert.equal(r.store.nativeTrackEndCount, 1)
})

await run('the queue end pauses and rewinds the native session so the controls match the audio', async () => {
  const r = await runtime()
  r.store.playAll([track('101')])
  await flush()
  r.store.initEvents()
  const generation = r.calls.find(call => call.command === 'play_url_streaming').args.requestGeneration
  const playbackCommands = () => r.calls
    .filter(call => ['pause', 'resume', 'seek'].includes(call.command))
    .map(call => call.command === 'seek' ? `seek:${call.args.positionMs}` : call.command)
  r.events.get('player:track-ended')({
    payload: { requestGeneration: generation, positionMs: 180000, durationMs: 180000, endedTransition: 1 },
  })
  await flush()
  assert.equal(r.store.isPlaying, false)
  assert.equal(r.store.positionMs, 0)
  // 后端曲终后仍停在曲尾且未暂停；不倒回的话，下次「播放」会立刻又播完，拖动进度条则会在 ▶ 下出声
  assert.deepEqual(playbackCommands(), ['pause', 'seek:0'])

  await r.store.togglePlayPause()
  await flush()
  assert.equal(r.store.isPlaying, true)
  assert.deepEqual(playbackCommands(), ['pause', 'seek:0', 'resume'], 'playing again resumes the rewound session')
})

await run('a tray or system media action can start a restored queue before any playback', async () => {
  const first = track('101')
  const r = await runtime({ playbackState: { queue: [first], queueIndex: 0, hasPlaybackSession: true, currentTrackId: first.id } })
  assert.equal(r.store.currentTrack.id, first.id)
  assert.equal(r.store.isPlaying, false)
  r.store.initEvents()
  r.events.get('media:toggle')()
  await flush()
  assert.equal(r.store.isPlaying, true)
  assert.equal(r.calls.filter(call => call.command === 'play_url_streaming').length, 1)
})

async function restoreTrayPlayer({ isPlaying = true, ended = false, loadedGeneration = 42 } = {}) {
  const first = track('101')
  const playbackState = { queue: [first, track('102')], queueIndex: 0, hasPlaybackSession: true, currentTrackId: first.id }
  const playback = {
    trackKey: request.loadedPlaybackTrackKey(first), generation: 42, positionMs: 1000,
    repeatMode: 'all', shuffleEnabled: true, shuffleBag: [1], shuffleHistory: [], shuffleFuture: [],
    downloadPath: null, audioInfo: null, fromCache: true, streamUrl: null, resolvedAt: 0,
  }
  const trayRestore = {
    snapshot: { playback }, isPlaying, ended, loadedGeneration, positionMs: ended ? 180000 : 34000, durationMs: 180000,
  }
  const result = await runtime({ playbackState, trayRestore })
  result.store.initEvents()
  return result
}

await run('restoring a live tray session keeps the native generation, clock and shuffle order', async () => {
  const r = await restoreTrayPlayer()
  assert.equal(r.store.isPlaying, true)
  assert.equal(r.store.positionMs, 34000)
  assert.equal(r.store.playbackGenerationFloor(), 42)
  assert.equal(r.store.repeatMode, 'all')
  assert.deepEqual(r.store.trayPlaybackState().shuffleBag, [1])
  assert.equal(r.store.isPlayingFromCache, true)
  r.events.get('player:position')({ payload: { positionMs: 47000, durationMs: 180000, requestGeneration: 42 } })
  assert.equal(r.store.positionMs, 47000)
  await r.store.seekTo(60000)
  assert.equal(r.calls.find(call => call.command === 'seek').args.requestGeneration, 42)
  assert.equal(r.calls.some(call => ['play_url_streaming', 'set_audio_output_device', 'resume'].includes(call.command)), false)
})

await run('a paused tray session resumes without reloading the song', async () => {
  const r = await restoreTrayPlayer({ isPlaying: false })
  assert.equal(r.store.isPlaying, false)
  await r.store.togglePlayPause()
  assert.equal(r.calls.filter(call => call.command === 'resume').length, 1)
  assert.equal(r.calls.some(call => call.command === 'play_url_streaming'), false)
})

await run('a stale tray generation cannot take over a new native session', async () => {
  const r = await restoreTrayPlayer({ loadedGeneration: 43 })
  assert.equal(r.store.isPlaying, false)
  assert.equal(r.store.loadedPlaybackTrackKey, null)
  assert.equal(r.store.positionMs, 1000)
})

await run('a track ending without a window advances exactly once after a background wake', async () => {
  const r = await restoreTrayPlayer({ isPlaying: false, ended: true })
  const payload = { requestGeneration: 42, endedTransition: 7, positionMs: 180000, durationMs: 180000 }
  r.events.get('player:track-ended')({ payload })
  r.events.get('player:position')({ payload })
  await flush()
  assert.equal(r.store.currentTrack.id, 'netease:102')
  assert.equal(r.calls.filter(call => call.command === 'play_url_streaming').length, 1)
})

await run('a tray or system media toggle on an empty queue stays idle', async () => {
  const r = await runtime()
  r.store.initEvents()
  r.events.get('media:toggle')()
  await flush()
  assert.equal(r.store.isPlaying, false)
  assert.equal(r.calls.some(call => call.command === 'resume'), false)
})

for (const [name, options, item] of [
  ['playback cache', { cached: true }, track('201')],
  ['fast playback fallback', { streamingError: true }, track('202')],
  ['downloaded file', { downloaded: true }, track('203')],
  ['local file', {}, { ...track('204'), id: 'local:204', source: 'local', audioUrl: 'C:/Music/local.flac' }],
  ['online local-source fallback', { localFallback: true, resolve: () => ({ url: null, bitrate: 0, format: '', unavailable_reason: 'no_permission' }) }, track('205')],
]) {
  await run(`${name} also gains active decoder properties`, async () => {
    const r = await runtime(options); await r.store.play(item); await flush()
    assert.equal(r.store.playError, null)
    assert.equal(r.metadata.length, 1)
    assert.equal(r.store.audioInfo.sampleRateHz, 96000)
    assert.equal(r.store.audioInfo.bitDepth, 24)
    assert.equal(r.store.audioInfo.channelCount, 2)
    if (options.cached) assert.equal(r.store.audioInfo.qualityKey, 'hires')
  })
}

await run('crossfade uses the new decoded source metadata', async () => {
  let index = 0
  const r = await runtime({ crossfade: true, metadata: () => ({ ...properties, sampleRateHz: ++index === 1 ? 96000 : 48000 }) })
  await r.store.play(track('301')); await flush()
  await r.store.play(track('302')); await flush()
  assert.ok(r.calls.some(call => call.command === 'crossfade_url_streaming'))
  assert.equal(r.store.audioInfo.sampleRateHz, 48000)
})

for (const sameTrack of [false, true]) {
  await run(`late decoder metadata cannot overwrite ${sameTrack ? 'same-track replay' : 'a newer track'}`, async () => {
    const old = deferred(); let index = 0
    const r = await runtime({ metadata: () => ++index === 1 ? old.promise : { ...properties, sampleRateHz: 48000, bitDepth: 16 } })
    await r.store.play(track('401'))
    await r.store.play(track(sameTrack ? '401' : '402'), 'local', 0, true); await flush()
    old.resolve(properties); await flush()
    assert.equal(r.store.audioInfo.sampleRateHz, 48000)
    assert.equal(r.store.audioInfo.bitDepth, 16)
  })
}

await run('a listener without control is stopped before the player changes, but safety pauses still work', async () => {
  const toasts = []
  const listenTogether = { isConnected: true, roomId: null, isController: false, localControlRestriction: null }
  const r = await runtime({ toasts, listenTogether })
  await r.store.play(track('601')); await flush()
  assert.equal(r.store.isPlaying, true)
  listenTogether.roomId = 'ABC234'
  listenTogether.localControlRestriction = 'member_control_disabled'
  const commands = r.calls.length
  await r.store.pause()
  await r.store.next()
  await r.store.seekTo(30000)
  assert.equal(r.store.isPlaying, true, 'the blocked pause leaves the player in step with the room')
  assert.ok(!r.calls.slice(commands).some(call => ['pause', 'seek'].includes(call.command)))
  assert.deepEqual(toasts, Array(3).fill('listen_together.control_blocked_member_control'))
  await r.store.pause('local_safety')
  assert.equal(r.store.isPlaying, false, 'a sleep-timer pause is not a room control')
})

await run('local files cannot be started while in a Listen Together room', async () => {
  const toasts = []
  const listenTogether = { isConnected: true, roomId: 'ABC234', isController: true, localControlRestriction: null }
  const r = await runtime({ toasts, listenTogether })
  await r.store.play({ ...track('602'), id: 'local:602', source: 'local', audioUrl: 'C:/Music/local.flac' })
  assert.equal(r.store.currentTrack, null)
  assert.deepEqual(toasts, ['listen_together.local_playback_blocked'])
  await r.store.play(track('603'))
  assert.equal(r.store.currentTrack?.id, 'netease:603', 'online tracks are still allowed')
})

await run('seeking the same decoded source does not discard its pending properties', async () => {
  const pending = deferred(), r = await runtime({ metadata: () => pending.promise })
  await r.store.play(track('451'))
  await r.store.seekTo(80000)
  pending.resolve(properties); await flush()
  assert.equal(r.store.audioInfo.sampleRateHz, 96000)
  assert.equal(r.store.audioInfo.bitDepth, 24)
  assert.equal(r.store.positionMs, 80000)
})

await run('same-generation session removal blocks delayed metadata', async () => {
  const pending = deferred(), r = await runtime({ metadata: () => pending.promise })
  await r.store.play(track('501'))
  r.store.hasPlaybackSession = false
  pending.resolve(properties); await flush()
  assert.equal(r.store.audioInfo.sampleRateHz, undefined)
})

await run('file release blocks delayed metadata while preserving pause state', async () => {
  const pending = deferred(), changed = deferred(), r = await runtime({ downloaded: true, metadata: () => pending.promise })
  await r.store.play(track('601')); await r.store.pause()
  const operation = r.store.withReleasedAudioFile('C:/Music/download.flac', () => changed.promise)
  await flush(); pending.resolve(properties); await flush()
  assert.equal(r.store.audioInfo, null)
  changed.resolve(); await operation
  assert.equal(r.store.isPlaying, false)
})

await run('late local file probe cannot replace already merged decoder properties', async () => {
  const pending = deferred(), r = await runtime({ downloaded: true, localInfo: () => pending.promise })
  await r.store.play(track('701')); await flush()
  assert.equal(r.store.audioInfo.sampleRateHz, 96000)
  pending.resolve({ format: 'FLAC', sampleRateHz: 44100, bitDepth: 16, channelCount: 1 }); await flush()
  assert.equal(r.store.audioInfo.sampleRateHz, 96000)
  assert.equal(r.store.audioInfo.bitDepth, 24)
  assert.equal(r.store.audioInfo.channelCount, 2)
})

await run('late local probe cannot restore metadata after file release', async () => {
  const local = deferred(), changed = deferred(), r = await runtime({ downloaded: true, localInfo: () => local.promise })
  await r.store.play(track('711')); await r.store.pause()
  const operation = r.store.withReleasedAudioFile('C:/Music/download.flac', () => changed.promise)
  await flush()
  assert.equal(r.store.audioInfo, null)
  local.resolve({ format: 'FLAC', bitrate: 2800, sampleRateHz: 44100 }); await flush()
  assert.equal(r.store.audioInfo, null, 'session visibility alone must not let a previous generation restore released file info')
  changed.resolve(); await operation
})

await run('sparse native average bitrate fills missing cache metadata without inventing parameters', async () => {
  const r = await runtime({ cached: true, metadata: () => ({ bitrate: 3000 }) })
  await r.store.play(track('721')); await flush()
  assert.equal(r.store.audioInfo.bitrate, 3000)
  assert.equal(r.store.audioInfo.codec, undefined)
  assert.equal(r.store.audioInfo.sampleRateHz, undefined)
  assert.equal(r.store.audioInfo.bitDepth, undefined)
  assert.equal(r.store.audioInfo.channelCount, undefined)
  assert.equal(r.store.audioInfo.qualityKey, 'hires')
  assert.equal(r.store.audioInfo.source, 'netease')
})

await run('platform bitrate remains authoritative when decoder reports a different average', async () => {
  const r = await runtime({ metadata: () => ({ ...properties, bitrate: 3000 }) })
  await r.store.play(track('731')); await flush()
  assert.equal(r.store.audioInfo.bitrate, 2964)
  assert.equal(r.store.audioInfo.sampleRateHz, 96000)
})

for (const late of [false, true]) {
  await run(`local file bitrate wins over decoder average when its probe ${late ? 'finishes late' : 'finishes first'}`, async () => {
    const local = deferred(), r = await runtime({ downloaded: true, metadata: () => ({ ...properties, bitrate: 3000 }), localInfo: () => late ? local.promise : { format: 'FLAC', bitrate: 2800 } })
    await r.store.play(track('741')); await flush()
    if (late) {
      assert.equal(r.store.audioInfo.bitrate, 3000)
      local.resolve({ format: 'FLAC', bitrate: 2800 }); await flush()
    }
    assert.equal(r.store.audioInfo.bitrate, 2800)
    assert.equal(r.store.audioInfo.sampleRateHz, 96000)
  })
}

await run('invalid native fields cannot erase platform metadata or leak quality/source changes', async () => {
  const r = await runtime({ metadata: () => ({ sampleRateHz: NaN, bitDepth: 0, channelCount: 2.5, bitrate: -1, codec: '   ', qualityKey: 'unknown', source: 'local' }) })
  await r.store.play(track('801')); await flush()
  assert.equal(r.store.audioInfo.bitrate, 2964)
  assert.equal(r.store.audioInfo.codec, 'FLAC')
  assert.equal(r.store.audioInfo.sampleRateHz, undefined)
  assert.equal(r.store.audioInfo.channelCount, undefined)
  assert.equal(r.store.audioInfo.bitDepth, undefined)
  assert.equal(r.store.audioInfo.source, 'netease')
  assert.equal(r.store.audioInfo.qualityKey, 'hires')
})

for (const [name, metadata] of [['missing metadata', () => null], ['metadata failure', () => { throw new Error('decoder properties unavailable') }]]) {
  await run(`${name} leaves successful playback and platform info intact`, async () => {
    const r = await runtime({ metadata }); await r.store.play(track('901')); await flush()
    assert.equal(r.metadata.length, 1)
    assert.equal(r.store.isPlaying, true)
    assert.equal(r.store.playError, null)
    assert.equal(r.store.audioInfo.bitrate, 2964)
    assert.equal(r.store.audioInfo.codec, 'FLAC')
  })
}

await run('native property loader accepts fractional kbps and trimmed codec without inventing absent fields', async () => {
  const calls = [], updates = []
  const module = await load(metadataText, { '@tauri-apps/api/event': noEvents, '@tauri-apps/api/core': { invoke: async (command, args) => {
    calls.push({ command, args }); return { bitrate: 193.5, codec: ' Opus ', bitDepth: null }
  } } })
  await module.loadPlaybackAudioInfo(42, () => false, info => updates.push(info))
  assert.equal(calls.length, 0)
  await module.loadPlaybackAudioInfo(42, () => true, info => updates.push(info))
  assert.deepEqual(calls, [{ command: 'get_playback_audio_info', args: { requestGeneration: 42 } }])
  assert.deepEqual(updates, [{ bitrate: 193.5, codec: 'Opus' }])
})

await run('a picked long-form track resumes where it was left and navigation starts over', async () => {
  const writes = []
  const history = { record() {}, rememberedPosition: () => 600_000, updateResumePosition: (item, position) => writes.push([item.id, position]) }
  const toasts = []
  const r = await runtime({
    history,
    toasts,
    durationMs: 3_600_000,
    resolve: args => ({ url: `https://audio.example/${args.songId}.mp3`, bitrate: 320000, format: 'mp3', level: 'exhigh', duration_ms: 3_600_000 }),
  })
  const episode = id => ({ ...track(id), durationMs: 3_600_000 })
  const starts = () => r.calls.filter(call => call.command === 'play_url_streaming').map(call => call.args.startPositionMs)
  r.store.playAll([episode('301'), episode('302')]); await flush()
  assert.deepEqual(toasts, [])
  assert.deepEqual(starts(), [600_000])
  await r.store.next(); await flush()
  assert.deepEqual(starts(), [600_000, 0], 'next must not jump into a remembered position')
  assert.deepEqual(writes, [['netease:301', 600_000]], 'switching away remembers where the previous episode was left')
})

await run('the remembered position is ignored when the setting is off or the track is short', async () => {
  const history = { record() {}, rememberedPosition: () => 600_000, updateResumePosition() {} }
  const off = await runtime({ history, rememberLongForm: false })
  await off.store.play({ ...track('311'), durationMs: 3_600_000 }); await flush()
  const short = await runtime({ history })
  await short.store.play({ ...track('312'), durationMs: 14 * 60_000 }); await flush()
  for (const r of [off, short]) {
    assert.equal(r.calls.find(call => call.command === 'play_url_streaming').args.startPositionMs, 0)
  }
})

await run('a host shares NetEase links per quality group and tags what it plays', async () => {
  const levels = []
  const r = await runtime({
    resolve: args => {
      levels.push(args.quality)
      // 没有超清母带：请求 sky 时平台退回无损
      const level = args.quality === 'sky' ? 'lossless' : args.quality
      return { url: `https://m701.music.126.net/${level}.flac`, bitrate: 1000000, format: 'flac', level, duration_ms: 180000 }
    },
  })
  const song = track('401')
  assert.deepEqual(await r.store.resolveShareableStreamUrls(song), [
    'https://m701.music.126.net/hires.flac#neriplayer-ltw-quality=netease:hires',
    'https://m701.music.126.net/exhigh.flac#neriplayer-ltw-quality=netease:exhigh',
    'https://m701.music.126.net/lossless.flac#neriplayer-ltw-quality=netease:lossless',
  ], 'the preferred quality first, then exhigh and lossless (Android takes three groups)')

  await r.store.play(song); await flush()
  assert.deepEqual(r.store.getCurrentStreamUrls(song.id), ['https://m701.music.126.net/hires.flac#neriplayer-ltw-quality=netease:hires'])
  assert.equal(r.store.getCurrentStreamUrl(song.id), 'https://m701.music.126.net/hires.flac#neriplayer-ltw-quality=netease:hires')
})

await run('a link received from the room keeps the host tag and an untagged one gets none', async () => {
  const r = await runtime()
  const tagged = 'https://m701.music.126.net/a.flac#neriplayer-ltw-quality=netease:lossless'
  await r.store.play({ ...track('402'), audioUrl: tagged, syncPayload: { channelId: 'netease', streamUrls: [tagged] } }); await flush()
  assert.equal(r.store.getCurrentStreamUrl('netease:402'), tagged)
  const untagged = 'https://m701.music.126.net/b.flac'
  await r.store.play({ ...track('403'), audioUrl: untagged }); await flush()
  assert.equal(r.store.getCurrentStreamUrl('netease:403'), untagged, 'the quality of a direct link is unknown')
})

await run('plays count toward the local playlist the queue was started from', async () => {
  const r = await runtime()
  const member = { ...track('501'), playlistKey: 'netease:501|Album' }
  const other = track('502')
  r.store.playAll([member], member.id, member.playlistKey, '42'); await flush()
  assert.equal(r.store.localPlaylistIdFor(member), '42')
  r.store.addToQueueEnd(other)
  assert.equal(r.store.localPlaylistIdFor(other), null, 'a song queued from elsewhere is not a playlist play')
  r.store.playAll([member]); await flush()
  assert.equal(r.store.localPlaylistIdFor(member), null, 'another queue clears the source')
  r.store.shufflePlay([member], '43'); await flush()
  assert.equal(r.store.localPlaylistIdFor(member), '43')
})

for (const playbackPath of ['cached', 'downloaded']) {
  await run(`${playbackPath} Bilibili playback resolves a missing CID and applies the matching page at the current position`, async () => {
    const targets = deferred()
    const item = { ...track('cached'), id: 'bilibili:BVcached', source: 'bilibili', album: '' }
    const rules = [101, 102].map(cid => ({ bvid: 'BVcached', cid, intervals: [{ startMs: 1000, endMs: cid === 101 ? 5000 : 8000 }], modifiedAt: 10, isDeleted: false }))
    const r = await runtime({ [playbackPath]: true, biliTargets: () => targets.promise, biliRules: rules })
    await r.store.play(item); await flush()
    assert.equal(r.store.currentBiliVideoSkipTarget, null)
    assert.equal(r.calls.filter(call => call.command === 'get_bili_video_skip_targets').length, 1)
    assert.ok(!r.calls.some(call => call.command === 'get_bili_audio_url'), 'cache and download playback do not need online stream resolution')
    const start = r.calls.find(call => call.command === (playbackPath === 'cached' ? 'play_cached_audio_candidates' : 'play_file'))
    const generation = start.args.request?.requestGeneration ?? start.args.requestGeneration
    r.events.get('player:position')({ payload: { requestGeneration: generation, positionMs: 1000, durationMs: 180000 } })
    assert.ok(!r.calls.some(call => call.command === 'seek'), 'multiple pages cannot use a BVID-only fallback')
    targets.resolve([{ bvid: 'BVcached', cid: 101 }, { bvid: 'BVcached', cid: 102 }]); await flush()
    assert.deepEqual(r.store.currentBiliVideoSkipTarget, { bvid: 'BVcached', cid: 101 })
    assert.equal(r.calls.findLast(call => call.command === 'seek').args.positionMs, 5000)
    assert.equal(r.store.currentTrack.album, 'Bilibili|101|BVcached')
    assert.equal(r.store.currentTrack.syncPayload, undefined)
  })
}

for (const named of ['title', 'syncPayload']) {
  await run(`cached Bilibili playback without a CID picks the page named by the song ${named}, like stream resolution`, async () => {
    // 取流按歌名挑了第 2 P 并缓存下来；缓存播放绕过取流，补全的分 P 也必须是第 2 P
    const item = named === 'title'
      ? { ...track('第二首'), id: 'bilibili:BVcached', source: 'bilibili', album: '' }
      : { ...track('显示名'), id: 'bilibili:BVcached', source: 'bilibili', album: '', syncPayload: { channelId: 'bilibili', name: '第二首' } }
    const rules = [101, 102].map(cid => ({ bvid: 'BVcached', cid, intervals: [{ startMs: 1000, endMs: cid === 101 ? 5000 : 8000 }], modifiedAt: 10, isDeleted: false }))
    const r = await runtime({ cached: true, biliRules: rules, biliTargets: () => [
      { bvid: 'BVcached', cid: 101, label: 'Intro', durationMs: 60000 },
      { bvid: 'BVcached', cid: 102, label: '第二首', durationMs: 180000 },
    ] })
    await r.store.play(item); await flush()
    assert.deepEqual(r.store.currentBiliVideoSkipTarget, { bvid: 'BVcached', cid: 102 })
    const start = r.calls.find(call => call.command === 'play_cached_audio_candidates')
    const generation = start.args.request?.requestGeneration ?? start.args.requestGeneration
    r.events.get('player:position')({ payload: { requestGeneration: generation, positionMs: 1000, durationMs: 180000 } }); await flush()
    assert.equal(r.calls.findLast(call => call.command === 'seek').args.positionMs, 8000)
    assert.equal(r.store.currentTrack.album, 'Bilibili|102|BVcached')
  })
}

await run('late Bilibili page resolution cannot overwrite a newer playback session', async () => {
  const targets = deferred()
  const r = await runtime({ downloaded: true, biliTargets: () => targets.promise })
  await r.store.play({ ...track('old'), id: 'bilibili:BVold', source: 'bilibili', album: '' })
  await r.store.play({ ...track('new'), id: 'bilibili:BVnew', source: 'bilibili', album: 'Bilibili|202' })
  assert.equal(r.calls.filter(call => call.command === 'get_bili_video_skip_targets').length, 1, 'explicit targets do not start another page lookup')
  targets.resolve([{ bvid: 'BVold', cid: 101 }]); await flush()
  assert.deepEqual(r.store.currentBiliVideoSkipTarget, { bvid: 'BVnew', cid: 202 })
  assert.equal(r.store.currentTrack.id, 'bilibili:BVnew')
  assert.notEqual(r.store.currentTrack.syncPayload?.subAudioId, '101')
})

for (const staleIdentity of [false, true]) {
  await run(`offline downloaded page identity overrides ${staleIdentity ? 'a stale queue CID' : 'a queue without a CID'}`, async () => {
    const item = {
      ...track('offline'), id: 'bilibili:BVoffline', source: 'bilibili', album: '',
      ...(staleIdentity ? { syncPayload: { channelId: 'bilibili', subAudioId: '101', album: 'Bilibili|101|BVoffline' } } : {}),
    }
    const rules = [101, 102].map(cid => ({ bvid: 'BVoffline', cid, intervals: [{ startMs: 1000, endMs: cid === 101 ? 5000 : 8000 }], modifiedAt: 10, isDeleted: false }))
    const r = await runtime({
      downloaded: { album: 'Bilibili|102|BVoffline', source: 'bilibili' }, biliRules: rules,
      biliTargets: () => { throw new Error('offline') },
    })
    await r.store.play(item); await flush()
    assert.deepEqual(r.store.currentBiliVideoSkipTarget, { bvid: 'BVoffline', cid: 102 })
    const generation = r.calls.find(call => call.command === 'play_file').args.requestGeneration
    r.events.get('player:position')({ payload: { requestGeneration: generation, positionMs: 1000, durationMs: 180000 } }); await flush()
    assert.equal(r.calls.findLast(call => call.command === 'seek').args.positionMs, 8000)
    assert.equal(r.store.currentTrack.album, 'Bilibili|102|BVoffline')
    if (staleIdentity) {
      assert.equal(r.store.currentTrack.syncPayload.subAudioId, '102')
      assert.equal(r.store.currentTrack.syncPayload.audioId, 'BVoffline')
    } else assert.equal(r.store.currentTrack.syncPayload, undefined)
    assert.ok(!r.calls.some(call => call.command === 'get_bili_audio_url'))
  })
}

await run('a non-Bilibili track keeps its origin when a downloaded fallback came from Bilibili', async () => {
  const item = { ...track('netease-origin'), syncPayload: { channelId: 'netease', audioId: 'netease-origin' } }
  const r = await runtime({ downloaded: { album: 'Bilibili|102|BVoffline', source: 'bilibili' } })
  await r.store.play(item); await flush()
  assert.equal(r.store.currentBiliVideoSkipTarget, null)
  assert.deepEqual(r.store.currentTrack.syncPayload, item.syncPayload)
})

await run('resolving a Bilibili target preserves full track metadata without creating a partial sync payload', async () => {
  const item = { ...track('full-metadata'), id: 'bilibili:BVmetadata', source: 'bilibili', album: '' }
  const r = await runtime({ downloaded: true, biliTargets: async () => [{ bvid: 'BVmetadata', cid: 301 }] })
  await r.store.play(item); await flush()
  assert.deepEqual(r.store.currentBiliVideoSkipTarget, { bvid: 'BVmetadata', cid: 301 })
  assert.equal(r.store.currentTrack.syncPayload, undefined)
  assert.equal(r.store.currentTrack.album, 'Bilibili|301|BVmetadata')
  assert.equal(r.store.currentTrack.title, item.title)
  assert.equal(r.store.currentTrack.artist, item.artist)
})

if (failures) process.exitCode = 1
else console.log('native playback audio info store regressions passed')
