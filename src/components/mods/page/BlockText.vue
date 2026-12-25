<script setup lang="ts">
// 一段文字，或者读好的 Markdown。都当普通文字画，脚本写的标签不会生效
import { computed } from 'vue'
import { boxCss, colorCss, inkVariables } from '@/modules/mods/page/css'
import type { PageParagraph, PageSpan, TextBlock } from '@/modules/mods/page/model'
import { usePageScene } from './scene'

const props = defineProps<{ block: TextBlock }>()
const { page, openLink } = usePageScene()

const LINE = 1.35
const look = computed(() => {
  const { size, weight, color, align, lines } = props.block.look
  return {
    ...boxCss(props.block.box), ...inkVariables(props.block.box),
    ...(size ? { fontSize: `calc(${size}px * var(--text-scale, 1))`, lineHeight: LINE } : {}),
    ...(weight ? { fontWeight: weight } : {}),
    ...(color ? { color: colorCss(color) } : {}),
    ...(align ?? props.block.centered ? { textAlign: align ?? 'center' } : {}),
    ...(lines ? { '-webkit-line-clamp': lines } : {}),
  }
})
const paragraphs = computed<PageParagraph[]>(() => props.block.rich)

const isLink = (span: PageSpan) => !!(span.url ?? span.action)
const spanStyle = (span: PageSpan) => ({
  ...(span.color ? { color: colorCss(span.color) } : {}),
  ...(span.size ? { fontSize: `calc(${span.size}px * var(--text-scale, 1))` } : {}),
})
const indent = (paragraph: PageParagraph) => (paragraph.kind === 'item' ? { marginLeft: `${paragraph.level * 16}px` } : undefined)

function follow(span: PageSpan) {
  if (span.action) page.act(span.action)
  else if (span.url) openLink(span.url)
}
</script>

<template>
  <div class="page-text" :class="[block.style, { selectable: block.selectable, clamped: block.look.lines }]" :style="look">
    <template v-if="!paragraphs.length">{{ block.text }}</template>
    <component
      :is="paragraph.kind === 'code' ? 'pre' : 'div'"
      v-for="(paragraph, index) in paragraphs"
      :key="index"
      class="paragraph"
      :class="[paragraph.kind, `level-${Math.min(paragraph.level, 3)}`]"
      :style="indent(paragraph)"
    ><span v-if="paragraph.marker" class="marker">{{ paragraph.marker }}</span><span class="words"><component
      :is="isLink(span) ? 'button' : 'span'"
      v-for="(span, at) in paragraph.spans"
      :key="at"
      :type="isLink(span) ? 'button' : undefined"
      :class="{ bold: span.bold, italic: span.italic, underline: span.underline, strike: span.strike, 'inline-code': span.code && paragraph.kind !== 'code', link: isLink(span) }"
      :style="spanStyle(span)"
      :title="span.url ?? undefined"
      @click="follow(span)"
    >{{ span.text }}</component></span></component>
  </div>
</template>

<style scoped lang="scss">
.page-text {
  min-width: 0;
  color: var(--page-ink);
  font-size: var(--fs-14);
  line-height: 1.55;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}

.title { font-size: var(--fs-title); font-weight: 650; line-height: 1.35; }
.caption { color: var(--page-ink-soft); font-size: var(--fs-12); line-height: 1.45; }
.page-text.code { font-family: var(--font-mono, ui-monospace, Menlo, Consolas, monospace); font-size: var(--fs-12); }
.selectable { user-select: text; -webkit-user-select: text; }
.clamped { display: -webkit-box; -webkit-box-orient: vertical; overflow: hidden; }

.paragraph { display: flex; margin: 0; }
.paragraph + .paragraph { margin-top: 8px; }
.words { min-width: 0; flex: 1; }
.marker { flex-shrink: 0; min-width: 18px; padding-right: 6px; color: var(--page-ink-soft); }
.heading { font-weight: 700; }
.heading.level-1 { font-size: 1.45em; line-height: 1.3; }
.heading.level-2 { font-size: 1.22em; line-height: 1.35; }

.quote { padding-left: 12px; box-shadow: inset 3px 0 0 var(--md-primary); color: var(--page-ink-soft); }

.paragraph.code {
  padding: 12px;
  border-radius: 12px;
  background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
  font-family: var(--font-mono, ui-monospace, Menlo, Consolas, monospace);
  font-size: 0.92em;
  overflow-x: auto;
  white-space: pre;
}

.bold { font-weight: 600; }
.italic { font-style: italic; }
.underline { text-decoration: underline; }
.strike { text-decoration: line-through; }
.underline.strike { text-decoration: underline line-through; }

.inline-code {
  padding: 1px 5px;
  border-radius: 5px;
  background: color-mix(in srgb, var(--md-on-surface) 7%, transparent);
  font-family: var(--font-mono, ui-monospace, Menlo, Consolas, monospace);
  font-size: 0.92em;
}

.link {
  display: inline;
  padding: 0;
  border: 0;
  background: none;
  color: var(--md-primary);
  font: inherit;
  text-align: inherit;
  cursor: pointer;

  &.bold { font-weight: 600; }
  &:hover { text-decoration: underline; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; border-radius: 3px; }
}
</style>
