import { describe, expect, it } from 'vitest'
import { parseMarkdown, spansOf } from '../markdown'

const looks = (text: string) => spansOf(text).map(span => [
  span.text, [span.bold && 'b', span.italic && 'i', span.strike && 's', span.code && 'c'].filter(Boolean).join(''),
])

describe('markdown', () => {
  it('reads blocks', () => {
    const made = parseMarkdown('# Title #\nfirst\nsecond\n\n- a\n  1. b\n> quote\n```js\ncode  *x*\n```\nend')
    expect(made.map(one => [one.kind, one.level, one.marker, one.spans.map(span => span.text).join('')])).toEqual([
      ['heading', 1, '', 'Title'], ['body', 0, '', 'first\nsecond'], ['item', 0, '•', 'a'], ['item', 1, '1.', 'b'], ['quote', 0, '', 'quote'],
      ['code', 0, '', 'code  *x*'], ['body', 0, '', 'end'],
    ])
  })

  it('reads an open fence up to the end', () => {
    expect(parseMarkdown('```\ncode\n\nmore').map(one => [one.kind, one.spans[0].text])).toEqual([['code', 'code\n\nmore']])
  })

  it('reads marks inside marks', () => {
    expect(looks('**bold *both*** end')).toEqual([['bold ', 'b'], ['both', 'bi'], [' end', '']])
    expect(looks('~~old~~ `a*b*`')).toEqual([['old', 's'], [' ', ''], ['a*b*', 'c']])
  })

  it('keeps what is not a mark', () => {
    for (const text of ['a * b * c', 'snake_case_name', '2 ** 3', '*open', '[x](', '![a](b)', '<b>x</b>']) {
      expect(spansOf(text).map(span => span.text).join('')).toBe(text)
    }
    expect(looks('\\*plain\\*')).toEqual([['*plain*', '']])
  })

  it('only links to web pages and own pages', () => {
    expect(spansOf('[site](https://example.com/a)')[0].url).toBe('https://example.com/a')
    expect(spansOf('[own](page:about)')[0].action?.open?.page).toBe('about')
    expect(spansOf('[bad](javascript:alert(1))').every(span => !span.url && !span.action)).toBe(true)
  })

  it('does not get lost in many marks', () => {
    const text = '*'.repeat(3_000) + '_a_'.repeat(500)
    expect(spansOf(text).length).toBeGreaterThan(0)
  })
})
