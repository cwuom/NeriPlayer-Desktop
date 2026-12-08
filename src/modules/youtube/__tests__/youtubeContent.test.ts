import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import type { TrackInfo } from '@/types/track'
import {
  derivedYouTubeLocale,
  hidesYouTubeContent,
  isYouTubeMusicVideo,
  resolveYouTubeContentLocale,
  savedYouTubeCatalogKey,
  visibleYouTubeTracks,
  YOUTUBE_CONTENT_COUNTRIES,
  YOUTUBE_CONTENT_LANGUAGES,
  youtubeCatalogKey,
  youtubeContentLabel,
  type YouTubeContentPreferences,
} from '@/modules/youtube/youtubeContent'
import { parseYouTubePlaylistDetailTracks } from '@/modules/youtube/youtubePlaylistParse'

const prefs: YouTubeContentPreferences = {
  locale: 'zh-CN',
  youtubeContentLanguage: '',
  youtubeContentCountry: '',
  youtubeHideExplicit: false,
  youtubeHideMusicVideos: false,
}

function rustList(name: string): string[] {
  const source = readFileSync(
    new URL('../../../../src-tauri/crates/neri-platform/src/api/youtube/content/mod.rs', import.meta.url),
    'utf8',
  )
  const body = source.match(new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\]`))?.[1] ?? ''
  return [...body.matchAll(/"([^"]+)"/g)].map(match => match[1])
}

function card(id: string, type: string, explicit: boolean) {
  return {
    musicTwoRowItemRenderer: {
      id,
      navigationEndpoint: { watchEndpoint: { watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: type } } } },
      ...(explicit ? { subtitleBadges: [{ musicInlineBadgeRenderer: { icon: { iconType: 'MUSIC_EXPLICIT_BADGE' } } }] } : {}),
    },
  }
}

function track(id: string): TrackInfo {
  return { id, title: id, artist: '', album: '', durationMs: 0, coverUrl: '', audioUrl: '', source: 'youtube' }
}

describe('YouTube content preferences', () => {
  it('offers the same language and country choices as the backend', () => {
    expect([...YOUTUBE_CONTENT_LANGUAGES]).toEqual(rustList('CONTENT_LANGUAGE_TAGS'))
    expect([...YOUTUBE_CONTENT_COUNTRIES]).toEqual(rustList('CONTENT_COUNTRY_CODES'))
    expect(YOUTUBE_CONTENT_LANGUAGES).toHaveLength(41)
    expect(YOUTUBE_CONTENT_COUNTRIES).not.toContain('CN')
  })

  it('derives the same locale as the backend from the interface language', () => {
    expect(derivedYouTubeLocale('zh-CN')).toEqual({ hl: 'zh-CN', gl: 'JP' })
    expect(derivedYouTubeLocale('zh-TW')).toEqual({ hl: 'zh-TW', gl: 'TW' })
    expect(derivedYouTubeLocale('ja')).toEqual({ hl: 'ja', gl: 'JP' })
    expect(derivedYouTubeLocale('en')).toEqual({ hl: 'en-US', gl: 'US' })
    expect(derivedYouTubeLocale('fr')).toEqual({ hl: 'zh-CN', gl: 'JP' })
  })

  it('lets users override either field independently', () => {
    expect(resolveYouTubeContentLocale({ ...prefs, youtubeContentLanguage: 'ja' })).toEqual({ hl: 'ja', gl: 'JP' })
    expect(resolveYouTubeContentLocale({ ...prefs, youtubeContentCountry: 'CA' })).toEqual({ hl: 'zh-CN', gl: 'CA' })
    expect(resolveYouTubeContentLocale({ ...prefs, youtubeContentCountry: 'CN' })).toEqual({ hl: 'zh-CN', gl: 'JP' })
  })

  // 移植 Android catalogKeysIncludeResolvedLocaleAndFiltersButNotPlaylistSuggestionQueries
  it('keys catalogs by locale and, when asked, by filters', () => {
    const base = youtubeCatalogKey(prefs, true)
    for (const changed of [
      { ...prefs, youtubeHideExplicit: true },
      { ...prefs, youtubeHideMusicVideos: true },
      { ...prefs, youtubeContentLanguage: 'fr' },
      { ...prefs, youtubeContentCountry: 'GB' },
      { ...prefs, locale: 'en' },
    ]) {
      expect(youtubeCatalogKey(changed, true)).not.toBe(base)
    }
    expect(youtubeCatalogKey({ ...prefs, youtubeHideExplicit: true })).toBe(youtubeCatalogKey(prefs))
  })

  // 详情缓存键跟后端已采用的偏好走：还没读到存档时不给键，免得按未保存的前端值记下旧目录的结果
  it('derives detail cache catalogs only from the saved preferences', () => {
    expect(savedYouTubeCatalogKey(null)).toBeNull()
    expect(savedYouTubeCatalogKey(undefined, true)).toBeNull()
    expect(savedYouTubeCatalogKey(prefs)).toBe(youtubeCatalogKey(prefs))
    expect(savedYouTubeCatalogKey(prefs, true)).toBe(youtubeCatalogKey(prefs, true))
  })

  // 移植 Android savedPlaylistFiltersPreserveOrderOriginalSongsAndLegacyEntries
  it('hides only the selected kinds and keeps the original order', () => {
    const saved = ['explicit', 'legacy', 'video', 'both'].map(track)
    const labels = { explicit: 'EXPLICIT', video: 'MUSIC_VIDEO', both: 'EXPLICIT_MUSIC_VIDEO' } as const
    const ids = (hideExplicit: boolean, hideVideos: boolean) => visibleYouTubeTracks(saved, labels, {
      youtubeHideExplicit: hideExplicit, youtubeHideMusicVideos: hideVideos,
    }).map(item => item.id)
    expect(ids(true, false)).toEqual(['legacy', 'video'])
    expect(ids(false, true)).toEqual(['explicit', 'legacy'])
    expect(ids(true, true)).toEqual(['legacy'])
    expect(ids(false, false)).toEqual(['explicit', 'legacy', 'video', 'both'])
    expect(hidesYouTubeContent(null, { youtubeHideExplicit: true, youtubeHideMusicVideos: true })).toBe(false)
  })
})

describe('YouTube content labels', () => {
  // 移植 Android savedContentLabelsDistinguishTracksVideosAndExplicitBadges
  it('distinguishes tracks, videos and explicit badges', () => {
    const label = (type: string, explicit: boolean) => youtubeContentLabel(card('id', type, explicit).musicTwoRowItemRenderer)
    expect(label('MUSIC_VIDEO_TYPE_ATV', false)).toBeNull()
    expect(label('MUSIC_VIDEO_TYPE_ATV', true)).toBe('EXPLICIT')
    expect(label('MUSIC_VIDEO_TYPE_OMV', false)).toBe('MUSIC_VIDEO')
    expect(label('MUSIC_VIDEO_TYPE_UGC', true)).toBe('EXPLICIT_MUSIC_VIDEO')
  })

  it('falls back to the subtitle and, for cards only, the play target', () => {
    const row = (subtitle: string, type = '') => ({
      ...card('row', type, false).musicTwoRowItemRenderer,
      subtitle: { simpleText: subtitle },
      navigationEndpoint: { watchEndpoint: { videoId: 'v', watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: type } } } },
    })
    expect(isYouTubeMusicVideo(row('Video · Artist'), true)).toBe(true)
    expect(isYouTubeMusicVideo(row('Artist'), true)).toBe(true)
    expect(isYouTubeMusicVideo(row('Artist'), false)).toBe(false)
    expect(isYouTubeMusicVideo(row('Song · Artist'), true)).toBe(false)
    expect(isYouTubeMusicVideo(row('Video', 'MUSIC_VIDEO_TYPE_ATV'), true)).toBe(false)
  })

  it('reads the type label case- and space-insensitively and ignores unknown words', () => {
    const listRow = (label: string) => ({
      flexColumns: [
        { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: 'Title' }] } } },
        { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: label }, { text: ' • ' }, { text: 'Artist' }] } } },
      ],
      navigationEndpoint: { watchEndpoint: { videoId: 'v' } },
    })
    for (const label of ['Song', 'SONGS', '歌曲', '曲']) expect(isYouTubeMusicVideo(listRow(label), true), label).toBe(false)
    for (const label of ['Video', 'videos', '视频', 'M V']) expect(isYouTubeMusicVideo(listRow(label), false), label).toBe(true)
    // 认不出的标签按类型不明处理：卡片能直接播放就算 MV，原型属性名也不能被当成类型
    for (const label of ['Single', 'constructor', 'toString']) {
      expect(isYouTubeMusicVideo(listRow(label), true), label).toBe(true)
      expect(isYouTubeMusicVideo(listRow(label), false), label).toBe(false)
    }
  })

  it('labels playlist rows while keeping every track', () => {
    const row = (videoId: string, extra: object) => ({
      musicResponsiveListItemRenderer: {
        playlistItemData: { videoId },
        flexColumns: [
          { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: `Title ${videoId}` }] } } },
          { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: 'Artist' }] } } },
        ],
        ...extra,
      },
    })
    const data = {
      contents: { singleColumnBrowseResultsRenderer: { tabs: [{ tabRenderer: { content: { sectionListRenderer: { contents: [{
        musicPlaylistShelfRenderer: {
          contents: [
            row('plain', {}),
            row('explicit', { badges: [{ musicInlineBadgeRenderer: { icon: { iconType: 'MUSIC_EXPLICIT_BADGE' } } }] }),
            row('video', { overlay: { musicItemThumbnailOverlayRenderer: { content: { musicPlayButtonRenderer: { playNavigationEndpoint: {
              watchEndpoint: { videoId: 'video', watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: 'MUSIC_VIDEO_TYPE_OMV' } } },
            } } } } } }),
          ],
        },
      }] } } } }] } },
    }
    const { tracks, contentLabels } = parseYouTubePlaylistDetailTracks(data)
    expect(tracks.map(item => item.id)).toEqual(['youtube:plain', 'youtube:explicit', 'youtube:video'])
    expect(contentLabels).toEqual({ 'youtube:explicit': 'EXPLICIT', 'youtube:video': 'MUSIC_VIDEO' })
  })
})

describe('YouTube content settings section', () => {
  it('leaves catalog reloads to the single app-lifetime watcher in the recommend store', () => {
    const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8')
    const section = read('../../../components/settings/content/YouTubeContentSettings.vue')
    const recommend = read('../../../stores/recommend.ts')
    // 组件卸载后监听就没了：离开设置页后才保存成功时首页会一直留着旧目录
    expect(section).not.toMatch(/reloadYouTubeCatalog|savedSnapshot/)
    expect(recommend.match(/youtubeCatalogKey\(settings\.savedSnapshot, true\)/g)).toHaveLength(1)
  })
})
