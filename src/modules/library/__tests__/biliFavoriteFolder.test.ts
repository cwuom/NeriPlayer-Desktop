import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createInvokeRouter } from '@/stores/__tests__/storeTestUtils'
import { loadBiliFavoriteFolder } from '../biliFavoriteFolder'

const mocks = vi.hoisted(() => ({ router: null as ReturnType<typeof createInvokeRouter> | null }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))

describe('loadBiliFavoriteFolder', () => {
  const header = { id: 1001, fid: 10, mid: 42, title: '默认收藏夹', cover: 'https://i0.hdslb.com/c.jpg', media_count: 3, upper: { mid: 42, name: 'UP' } }
  const page = (medias: number[], hasMore: boolean, info: unknown = header) =>
    ({ code: 0, data: { info, medias: medias.map(id => ({ type: 2, id, bvid: `BV${id}` })), has_more: hasMore } })

  beforeEach(() => { mocks.router = createInvokeRouter() })

  it('reads the header from the first page without requesting folder info first', async () => {
    const router = mocks.router!
    router.on('get_bili_favorite_items', () => page([1, 2], true), () => page([3], false))
    const headers: unknown[] = []

    const loaded = await loadBiliFavoriteFolder(1001, () => true, info => headers.push(info))

    expect(router.callsOf('get_bili_fav_folder_info')).toEqual([])
    expect(router.callsOf('get_bili_favorite_items').map(call => call.args)).toEqual([
      { mediaId: 1001, page: 1 }, { mediaId: 1001, page: 2 },
    ])
    expect(headers).toEqual([header])
    expect(loaded).toMatchObject({ info: { mid: 42, fid: 10 }, capped: false })
    expect(loaded!.medias.map(item => (item as { id: number }).id)).toEqual([1, 2, 3])
  })

  it('falls back to folder info when the first page lacks the owner', async () => {
    const router = mocks.router!
    router.on('get_bili_favorite_items', () => page([1], false, { id: 1001, title: '默认收藏夹' }))
    router.on('get_bili_fav_folder_info', () => ({ data: header }))

    const loaded = await loadBiliFavoriteFolder(1001, () => true, () => {})

    expect(router.callsOf('get_bili_fav_folder_info').map(call => call.args)).toEqual([{ mediaId: 1001 }])
    expect(loaded?.info).toEqual(header)
  })

  it('stops at the page cap and drops results once superseded', async () => {
    const router = mocks.router!
    router.on('get_bili_favorite_items', () => page([1], true))
    expect((await loadBiliFavoriteFolder(1001, () => true, () => {}))?.capped).toBe(true)
    expect(router.callsOf('get_bili_favorite_items')).toHaveLength(50)

    let current = true
    const onHeader = vi.fn()
    router.set('get_bili_favorite_items', () => { current = false; return page([1], true) })
    expect(await loadBiliFavoriteFolder(1001, () => current, onHeader)).toBeNull()
    expect(onHeader).not.toHaveBeenCalled()
  })
})
