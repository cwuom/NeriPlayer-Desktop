// 轻量模式会在收进托盘后销毁主页面。分几步完成的操作（逐个导入、先建歌单再加歌、排队上报）
// 靠页面里的后续代码接着做，中途销毁页面，剩下的步骤就丢了。这类操作登记在这里，做完才释放页面
import { ref } from 'vue'

const running = ref(0)

/** 响应式：是否还有操作要靠页面接着做 */
export function hasPageWork(): boolean {
  return running.value > 0
}

/** 执行期间保留页面；成功、失败都会注销 */
export async function runPageWork<T>(work: () => Promise<T>): Promise<T> {
  running.value++
  try {
    return await work()
  } finally {
    running.value--
  }
}
