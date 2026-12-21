// @vitest-environment happy-dom
import { beforeEach, describe, expect, it } from 'vitest'
import { createRouter, createWebHistory, type Router } from 'vue-router'
import { restoreRoute } from '@/views/restoreRoute'

const component = { render: () => null }

function openWindow(): Router {
  return createRouter({
    history: createWebHistory(),
    routes: [
      { path: '/', name: 'home', meta: { section: 'home' }, component },
      { path: '/library', name: 'library', meta: { section: 'library' }, component },
      { path: '/playlist/local/:id', name: 'local-playlist', meta: { section: 'library' }, component },
    ],
  })
}

function back(router: Router): Promise<string> {
  return new Promise((resolve) => {
    const stop = router.afterEach((to) => {
      stop()
      resolve(to.fullPath)
    })
    router.back()
  })
}

beforeEach(() => window.history.replaceState(null, '', '/'))

describe('restoreRoute', () => {
  it('leaves the section root behind a detail page of a rebuilt window, so going back works', async () => {
    const router = openWindow()
    await restoreRoute(router, '/playlist/local/7?from=tray')
    expect(router.currentRoute.value.fullPath).toBe('/playlist/local/7?from=tray')
    expect(router.options.history.state.back).toBe('/library')
    expect(await back(router)).toBe('/library')
  })

  it('adds nothing when the page itself is a section root', async () => {
    const router = openWindow()
    await restoreRoute(router, '/library?tab=downloads')
    expect(router.currentRoute.value.fullPath).toBe('/library?tab=downloads')
    expect(router.options.history.state.back).toBeNull()
  })

  it('keeps the existing history when the page was only reloaded', async () => {
    window.history.replaceState({ back: '/', current: '/playlist/local/7', forward: null, position: 1, replaced: false, scroll: null }, '', '/playlist/local/7')
    const router = openWindow()
    await restoreRoute(router, '/playlist/local/7')
    expect(router.options.history.state.back).toBe('/')
  })

  it('ignores a route that no longer exists', async () => {
    const router = openWindow()
    await restoreRoute(router, '/gone')
    expect(router.options.history.state.current).toBe('/')
  })
})
