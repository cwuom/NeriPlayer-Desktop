import { describe, expect, it } from 'vitest'
import { AskDesk } from '../desk'

const never = () => new AbortController().signal
const shown = (desk: AskDesk<string>) => desk.open.value.map(entry => entry.content)

describe('questions', () => {
  it('come one after the other', async () => {
    const desk = new AskDesk<string>()
    const first = desk.ask('a', 'first', false, never())
    const second = desk.ask('b', 'second', false, never())
    expect(shown(desk)).toEqual(['first'])
    const [entry] = desk.open.value
    entry.reply('yes')
    entry.reply('again')
    expect(await first).toBe('yes')
    expect(shown(desk)).toEqual(['second'])
    desk.open.value[0].reply(null)
    expect(await second).toBeNull()
  })

  it('may stand on a dialog with blocks of the same mod', async () => {
    const desk = new AskDesk<string>()
    void desk.ask('a', 'blocks', true, never())
    void desk.ask('b', 'other', false, never())
    void desk.ask('a', 'above', true, never())
    void desk.ask('a', 'third', false, never())
    expect(shown(desk)).toEqual(['blocks', 'above'])
    desk.open.value[1].reply(null)
    expect(shown(desk)).toEqual(['blocks', 'third'])
    desk.open.value[1].reply(null)
    desk.open.value[0].reply(null)
    expect(shown(desk)).toEqual(['other'])
  })

  it('go away when the mod no longer waits', async () => {
    const desk = new AskDesk<string>()
    const [open, queued, late] = [new AbortController(), new AbortController(), new AbortController()]
    late.abort()
    const answers = [desk.ask('a', 'open', false, open.signal), desk.ask('b', 'queued', false, queued.signal), desk.ask('c', 'late', false, late.signal)]
    queued.abort()
    open.abort()
    expect(await Promise.all(answers)).toEqual([null, null, null])
    expect(shown(desk)).toEqual([])
  })
})
