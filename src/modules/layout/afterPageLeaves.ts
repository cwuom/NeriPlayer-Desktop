import { FLIGHT_MS } from './coverFlight'

/** 组件卸载时，播放页的元素还要在屏幕上滑半秒。画布、歌词这类自己管理画面的东西晚一点再销毁，
 *  不然页面刚开始往下走，内容就先空了 */
export function afterPageLeaves(release: () => void): void {
  setTimeout(release, FLIGHT_MS + 300)
}
