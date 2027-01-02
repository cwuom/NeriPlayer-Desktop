import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'
import * as pinyinPro from 'pinyin-pro'
import * as vue from 'vue'
import { compileScript, parse } from 'vue/compiler-sfc'
import { loadModule, subtitle } from './bili-subtitle-test-loader.mjs'

const read = path => readFile(new URL(path, import.meta.url), 'utf8')
const view = (await read('../src/views/SettingsView.vue')).replace(/\r\n/g, '\n')
// 分区定义、搜索逻辑与歌词面板已拆到 components/settings/
const sectionsSource = await read('../src/components/settings/useSettingsSections.ts')
const searchSource = await read('../src/components/settings/useSettingsSearch.ts')
const lyricsPanels = (await read('../src/components/settings/LyricsSettingsPanels.vue')).replace(/\r\n/g, '\n')
const indexSource = await read('../src/modules/settings/searchIndex.ts')
const exports = {}
new Function('exports', ts.transpileModule(indexSource, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(exports)
const index = exports.SETTINGS_SEARCH_INDEX

const sectionIds = [...sectionsSource.matchAll(/^\s+\| '(\w+)'$/gm)].map(match => match[1])
assert.ok(sectionIds.length >= 15, 'SettingsSectionId union is parsed')

const template = view.slice(view.indexOf('<template>')) + lyricsPanels.slice(lyricsPanels.indexOf('<template>'))
const panels = [...template.matchAll(/<div v-if="activeSettingsSection === '(\w+)'" class="settings-section-panel" data-section="(\w+)">/g)]
assert.ok(panels.length > 0, 'every settings panel carries data-section')
for (const [, shown, tagged] of panels) {
  assert.equal(shown, tagged, `panel ${shown} is tagged with its own section id`)
  assert.ok(sectionIds.includes(shown), `panel ${shown} is a declared section`)
}
for (const id of sectionIds) {
  assert.ok(panels.some(panel => panel[1] === id), `section ${id} has a panel`)
}

// 左栏的分组列出且只列出一遍全部分区，顺序与 SETTINGS_SECTION_IDS 一致
const navIds = [...sectionsSource.matchAll(/\{ id: '(\w+)', label:/g)].map(match => match[1])
const orderedIds = [...sectionsSource.match(/SETTINGS_SECTION_IDS: SettingsSectionId\[\] = \[([\s\S]*?)\]/)[1].matchAll(/'(\w+)'/g)].map(match => match[1])
assert.deepEqual(navIds, orderedIds, 'every section is listed once in the sidebar, in order')
assert.deepEqual([...navIds].sort(), [...sectionIds].sort())

const indexed = new Set(index.map(entry => `${entry.section}:${entry.title}`))
const missing = []
panels.forEach((panel, i) => {
  const body = template.slice(panel.index, panels[i + 1]?.index ?? template.length)
  for (const match of body.matchAll(/class="setting-title"[^>]*>\{\{ t\('([\w.]+)'\) \}\}/g)) {
    if (!indexed.has(`${panel[1]}:${match[1]}`)) missing.push(`${panel[1]}:${match[1]}`)
  }
})
// 拆成子组件的设置项同样要能搜到；反过来，索引里的标题也必须在某个分区的模板里真实存在，
// 否则搜得到却定位不到
const childFiles = {
  accounts: ['settings/accounts/ServerAccountSettings'],
  home: ['settings/appearance/HomeLayoutSetting', 'library/LibraryTabOrderSetting', 'settings/content/YouTubeContentSettings'],
  appearance: ['settings/appearance/ThemeAppearanceSettings', 'settings/appearance/AppIconSetting'],
  storage: ['settings/CacheLocationSetting'],
  performance: ['graphics/GraphicsModeSetting', 'graphics/HighRefreshRateSetting'],
  audio: ['settings/neural/KaraokeSetting'],
  lyrics: ['settings/neural/WordAlignmentSetting'],
  desktop_lyrics: ['settings/lyrics/LyricsApiSetting'],
  mods: ['mods/manage/ModList'],
  about: ['settings/update/GitHubProxySettings'],
}
// 模组页的一行是 ModCard，标题从属性传进去
const childTitle = /(?:class="setting-title"[^>]*>\s*\{\{ |<ModCard [^>]*?:title=")t\('([\w.]+)'\)/g
const rendered = new Set()
panels.forEach((panel, i) => {
  const body = template.slice(panel.index, panels[i + 1]?.index ?? template.length)
  for (const match of body.matchAll(/class="setting-title"[^>]*>\s*\{\{ t\('([\w.]+)'\) \}\}/g)) rendered.add(`${panel[1]}:${match[1]}`)
})
for (const [section, files] of Object.entries(childFiles)) {
  for (const file of files) {
    const source = await read(`../src/components/${file}.vue`)
    const titles = [...source.matchAll(childTitle)].map(match => match[1])
    assert.ok(titles.length > 0, `${file} renders setting titles`)
    for (const title of titles) {
      rendered.add(`${section}:${title}`)
      if (!indexed.has(`${section}:${title}`)) missing.push(`${section}:${title}`)
    }
  }
}
assert.deepEqual(missing, [], 'every static setting title is searchable')
// 音效、快捷键、字幕、音频信息和播放记录同步的标题由数据生成，不在模板里；字幕和播放记录同步在下面按真实渲染核对
const audioInfo = ['audio_bitrate', 'audio_format', 'audio_channels', 'audio_sample_rate', 'audio_bit_depth'].map(key => `settings.${key}`)
const stale = index.filter(entry => !['audio_effects', 'shortcuts'].includes(entry.section)
  && !/^(bili_subtitle\.|settings\.play_history_sync)/.test(entry.title) && !audioInfo.includes(entry.title) && entry.title !== 'settings.accounts'
  && !rendered.has(`${entry.section}:${entry.focus ?? entry.title}`)).map(entry => `${entry.section}:${entry.title}`)
assert.deepEqual(stale, [], 'every indexed title exists in its section')
for (const entry of index) assert.ok(sectionIds.includes(entry.section), `index entry ${entry.title} points to a real section`)

const matcher = {}
new Function('require', 'exports', ts.transpileModule(await read('../src/modules/search/textMatcher.ts'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(name => { assert.equal(name, 'pinyin-pro'); return pinyinPro }, matcher)
const parsed = ts.createSourceFile('useSettingsSearch.ts', searchSource, ts.ScriptTarget.ES2022, true)
const searchBody = parsed.statements.find(statement => ts.isFunctionDeclaration(statement) && statement.name?.text === 'useSettingsSearch').body.statements
const searchStatement = searchBody.find(statement => ts.isVariableStatement(statement)
  && statement.declarationList.declarations.some(declaration => declaration.name.getText(parsed) === 'settingsSearchResults'))
const searchCompiled = ts.transpileModule(searchStatement.getText(parsed), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText
function searchSettings(query, { mac = false, windows = false, linux = false } = {}) {
  return new Function('computed', 'settingsQuery', 'settingsNavGroups', 'SETTINGS_SEARCH_INDEX', 'SETTINGS_SECTION_IDS', 't', 'filterAndRank', 'searchValue', 'isMacPlatform', 'isWindowsPlatform', 'isLinuxPlatform', `${searchCompiled}\nreturn settingsSearchResults`)(
    callback => callback(), { value: query }, { value: [] }, index, sectionIds, key => key,
    matcher.filterAndRank, matcher.searchValue, mac, windows, linux,
  )
}
for (const mac of [false, true]) {
  const results = searchSettings('macOS', { mac })
  assert.equal(results.some(result => result.key === 'desktop_lyrics:desktop_lyrics.menu_bar'), mac,
    'macOS-only controls must only appear in search on macOS')
}
for (const windows of [false, true]) {
  const results = searchSettings('WASAPI', { windows })
  assert.equal(results.some(result => result.key === 'audio:settings.audio_exclusive'), windows,
    'WASAPI exclusive output must only appear in search on Windows')
}
for (const linux of [false, true]) {
  const results = searchSettings('refresh rate', { linux })
  assert.equal(results.some(result => result.key === 'performance:settings.high_refresh_rate'), linux,
    'the high refresh rate switch must only appear in search on Linux')
}

for (const [query, expected] of [
  ['长音', 'lyrics:settings.lyric_emphasis_threshold'],
  ['long note', 'lyrics:settings.lyric_emphasis_threshold'],
  ['歌词字体', 'lyrics:settings.lyric_font'],
  ['壁纸', 'appearance:settings.background_image'],
  ['灰色', 'quality:settings.netease_auto_source_switch'],
  ['卡顿', 'performance:settings.low_performance_mode'],
  ['语言', 'general:settings.language'],
  ['日志', 'performance:settings.log_level'],
  ['流光', 'now_playing:settings.dynamic_bg'],
  ['滚动', 'desktop_lyrics:desktop_lyrics.max_width'],
  ['max width', 'desktop_lyrics:desktop_lyrics.max_width'],
]) {
  const results = searchSettings(query)
  assert.ok(results.some(result => result.key === expected),
    `${expected} must be discoverable with ${query}`)
}

// Render the child component and exercise the parent's real search-focus function.
const subtitleSource = await read('../src/components/bilibili/BiliSubtitleSettings.vue')
const subtitleScript = compileScript(parse(subtitleSource).descriptor, {
  id: 'subtitle-search', genDefaultAs: 'component', inlineTemplate: true,
})
const subtitleCompiled = ts.transpileModule(subtitleScript.content, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText
const settings = vue.reactive({ biliCcSubtitleEnabled: true, biliCcSubtitleLanguage: 'zh', biliCcSubtitleAiFallback: true, biliCcSubtitleOffset: 0 })
const dependencies = {
  vue, 'vue-i18n': { useI18n: () => ({ t: key => key, locale: vue.ref('en') }) },
  '@/stores/settings': { useSettingsStore: () => settings },
  '@/modules/lyrics/biliSubtitle': subtitle,
  '@/modules/lyrics/biliSubtitleLoader': { biliSubtitleRevision: vue.ref(0), invalidateBiliSubtitleCache() {}, loadBiliSubtitleTracks: async () => ({ tracks: [] }) },
  '@/modules/lyrics/lyricOffset': loadModule('../src/modules/lyrics/lyricOffset.ts'),
  '@/components/ui/CustomSelect.vue': { default: { render: () => null } },
  '@/components/ui/EditableRangeValue.vue': { default: { render: () => null } },
}
const subtitleComponent = new Function('require', 'exports', `${subtitleCompiled}\nreturn component`)(name => {
  assert.ok(name in dependencies, name); return dependencies[name]
}, {})
function node(type, text = '') {
  const element = {
    type, text, props: {}, children: [], parent: null, scrolls: [], offsetWidth: 1,
    addEventListener() {},
    get textContent() { return this.text + this.children.map(child => child.textContent).join('') },
    matches(selector) { return (this.props.class ?? '').split(/\s+/).includes(selector.slice(1)) },
    querySelectorAll(selector) {
      return this.children.flatMap(child => [...(child.matches(selector) ? [child] : []), ...child.querySelectorAll(selector)])
    },
    closest(selector) { return this.matches(selector) ? this : this.parent?.closest(selector) },
    scrollIntoView(options) { this.scrolls.push(options) },
  }
  element.classList = {
    add(value) { element.props.class = `${element.props.class ?? ''} ${value}`.trim() },
    remove(value) { element.props.class = (element.props.class ?? '').split(/\s+/).filter(name => name !== value).join(' ') },
  }
  return element
}
const renderer = vue.createRenderer({
  createElement: type => node(type), createText: text => node('text', text), createComment: () => node('comment'),
  setText(element, text) { element.text = text },
  setElementText(element, text) { element.text = text; element.children = [] },
  patchProp(element, key, _, value) { element.props[key] = value },
  parentNode: element => element.parent,
  nextSibling: element => element.parent?.children[element.parent.children.indexOf(element) + 1] ?? null,
  insert(element, parent) { element.parent = parent; parent.children.push(element) },
  remove(element) { element.parent.children = element.parent.children.filter(child => child !== element) },
})
const focusStatement = searchBody.find(statement => ts.isFunctionDeclaration(statement) && statement.name?.text === 'focusSettingsItem')
const focusCompiled = ts.transpileModule(focusStatement.getText(parsed), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText
const root = node('panel'), timers = []
const focus = new Function('settingsContentRef', 'audioEffectsSettingsRef', 't', 'setTimeout', `${focusCompiled}\nreturn focusSettingsItem`)(
  { value: { querySelector(selector) { assert.equal(selector, '.settings-section-panel[data-section="lyrics"]'); return root } } },
  { value: null }, key => key, (callback, delay) => timers.push({ callback, delay }),
)
const app = renderer.createApp(subtitleComponent, { variant: 'settings', showOffset: false })
app.mount(root)
try {
  for (const title of ['bili_subtitle.title', 'bili_subtitle.language', 'bili_subtitle.ai_fallback']) {
    assert.ok(index.some(entry => entry.section === 'lyrics' && entry.title === title))
    await focus('lyrics', title)
    const highlighted = root.querySelectorAll('.search-highlight')
    assert.equal(highlighted.length, 1, `${title} must identify a rendered child card`)
    const card = highlighted[0]
    assert.ok(card.querySelectorAll('.setting-title').some(element => element.textContent === title))
    assert.deepEqual(card.scrolls, [{ block: 'center', behavior: 'smooth' }])
    assert.deepEqual(timers.map(timer => timer.delay), [1800], 'a rendered result needs no retries')
    timers.shift().callback()
    assert.deepEqual(root.querySelectorAll('.search-highlight'), [])
  }
} finally { app.unmount() }

// 播放记录同步的分组标题不在设置卡片里，结果必须落到能定位的卡片上
const historySource = await read('../src/components/settings/accounts/PlayHistorySyncSettings.vue')
const historyScript = compileScript(parse(historySource).descriptor, {
  id: 'play-history-search', genDefaultAs: 'component', inlineTemplate: true,
})
const historyCompiled = ts.transpileModule(historyScript.content, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText
const historyDependencies = {
  vue, pinia: { storeToRefs: vue.toRefs }, 'vue-i18n': { useI18n: () => ({ t: key => key }) },
  '@/stores/auth': { useAuthStore: () => ({ netease: { loggedIn: true }, bilibili: { loggedIn: true } }) },
  '@/stores/server': { useServerStore: () => ({ hasServers: true }) },
  '@/stores/settings': { useSettingsStore: () => vue.reactive({ neteasePlayHistorySyncEnabled: false, biliPlayHistorySyncEnabled: false, serverPlayHistorySyncEnabled: false }) },
}
const historyComponent = new Function('require', 'exports', `${historyCompiled}\nreturn component`)(name => {
  assert.ok(name in historyDependencies, name); return historyDependencies[name]
}, {})
const accountsRoot = node('panel'), accountsTimers = []
const focusAccounts = new Function('settingsContentRef', 'audioEffectsSettingsRef', 't', 'setTimeout', `${focusCompiled}\nreturn focusSettingsItem`)(
  { value: { querySelector(selector) { assert.equal(selector, '.settings-section-panel[data-section="accounts"]'); return accountsRoot } } },
  { value: null }, key => key, (callback, delay) => accountsTimers.push({ callback, delay }),
)
const historyEntries = index.filter(entry => entry.section === 'accounts' && entry.title.startsWith('settings.play_history_sync'))
assert.equal(historyEntries.length, 4, 'the group heading and every sync switch are searchable')
const historyApp = renderer.createApp(historyComponent)
historyApp.mount(accountsRoot)
try {
  for (const entry of historyEntries) {
    const result = searchSettings(entry.title).find(item => item.key === `accounts:${entry.title}`)
    assert.ok(result, `${entry.title} is listed in the search results`)
    const target = result.focusTitle ?? result.title
    await focusAccounts('accounts', target)
    const highlighted = accountsRoot.querySelectorAll('.search-highlight')
    assert.equal(highlighted.length, 1, `${entry.title} must scroll to a rendered setting card`)
    assert.ok(highlighted[0].querySelectorAll('.setting-title').some(element => element.textContent === target))
    assert.deepEqual(accountsTimers.map(timer => timer.delay), [1800], `${entry.title} needs no retries`)
    accountsTimers.shift().callback()
  }
} finally { historyApp.unmount() }

console.log(`Settings search index covers ${index.length} entries across ${panels.length} panels, including rendered subtitle cards`)
