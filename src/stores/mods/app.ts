// 模组对播放器、歌单、平台账号、历史和下载做的事，以及发给它们的事件和钩子
import { effectScope } from 'vue'
import { registerModOperations, type ModOperations } from '@/modules/mods/host'
import { correctSongs } from './app/corrections'
import { downloadOperations } from './app/downloads'
import { historyOperations } from './app/history'
import { tellLibrary } from './app/events/libraryEvents'
import { libraryOperations } from './app/library'
import { tellAnalysis } from './app/events/analysis'
import { tellLyrics } from './app/events/lyricEvents'
import { showModText } from './app/events/shownText'
import { platformOperations } from './app/platform'
import { askWhilePlaying } from './app/playbackHooks'
import { playerOperations } from './app/player'
import { tellPlayerEvents } from './app/events/playerEvents'
import { radioOperations } from './app/radio'
import { savedOperations } from './app/saved'
import { tellStart, tellStates } from './app/events/stateEvents'

const OPERATIONS: readonly ModOperations[] = [
  playerOperations, radioOperations, libraryOperations, savedOperations, platformOperations, historyOperations, downloadOperations,
]
/** 每一样都只在真的有模组订阅时才跟着看，没有人要时只剩一个比较 */
const FOLLOWERS = [tellStart, tellPlayerEvents, tellStates, tellLyrics, tellAnalysis, tellLibrary, askWhilePlaying, showModText, correctSongs]

/** 主窗口打开时调用一次，返回的函数用来收走 */
export function installModApp(): () => void {
  const stops = OPERATIONS.map(registerModOperations)
  const scope = effectScope(true)
  scope.run(() => FOLLOWERS.forEach(follow => follow()))
  return () => {
    scope.stop()
    stops.forEach(stop => stop())
  }
}
