import type { Router } from 'vue-router'

/**
 * 回到窗口重建前的页面。从托盘重建的窗口没有历史，直接停在详情页的话返回键没有地方可去：
 * 先垫上所属栏目的首页再进详情。刷新页面时历史还在，原地替换即可
 */
export async function restoreRoute(router: Router, path: string): Promise<void> {
  const target = router.resolve(path)
  if (!target.matched.length) return
  const { section } = target.meta
  if (typeof section === 'string' && section !== target.name && !router.options.history.state.back) {
    await router.replace({ name: section })
    await router.push(path)
  } else {
    await router.replace(path)
  }
}
