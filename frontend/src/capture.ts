import type { Binding } from './points'
import type { PointSeed } from './PointDialog.vue'

export type CaptureChoice = { kind: 'section' | 'element'; label: string; start: number; end: number }
export type CaptureSource = { id: string; revision: number; text: string; choices: CaptureChoice[] }

function cleanName(raw: string, fallback: string) {
  const text = raw.replace(/[\x00-\x1f\x7f]+/g, ' ').replace(/\s+/g, ' ').trim()
  return [...text].slice(0, 120).join('') || fallback
}

export function resolveCapture(
  source: CaptureSource,
  pageTitle: string,
  range?: { start: number; end: number; text: string },
  makeAnchor: () => string = () => crypto.randomUUID().replaceAll('-', ''),
): PointSeed | { blank: true } {
  const normalized = source.text.replace(/\r\n?/g, '\n')
  const lines = normalized.split('\n')
  const title = cleanName(pageTitle, '未命名知识点')
  function bind(kind: Binding['kind'], start: number, end: number, name = title): PointSeed {
    const binding: Binding = {
      note: source.id,
      title: pageTitle,
      revision: source.revision,
      anchor: kind === 'page' ? null : makeAnchor(),
      kind, start, end,
      state: 'ok',
    }
    return { name, home: null, bindings: [binding] }
  }
  if (!range) {
    if (normalized.trim()) return bind('page', 0, lines.length)
    return {
      name: title,
      home: source.id,
      bindings: [],
      notice: '该页尚无正文，已预填学科归属，可先保存为灰点，写完后再补充原文依据。',
    }
  }

  let s = Math.max(0, Math.min(lines.length, range.start))
  let e = Math.max(s, Math.min(lines.length, range.end))
  while (s < e && !lines[s].trim()) s++
  while (e > s && !lines[e - 1].trim()) e--
  if (s >= e) return { blank: true }

  // Only the original selection can request the whole page. Expanding a
  // heading or part of a fenced block can also happen to span the whole file.
  const selected = range.text.trim()
  if (!selected) return { blank: true }
  if (selected === normalized.trim()) return bind('page', 0, lines.length)

  const section = source.choices.find(
    (c) => c.kind === 'section' && s === c.start && (e === c.start + 1 || e === c.end),
  )
  if (section) return bind('section', section.start, section.end, cleanName(section.label, title))

  const element = source.choices.find(
    (c) => c.kind === 'element' && s >= c.start && e <= c.end,
  )
  if (element) return bind('element', element.start, element.end)

  let start = s
  let end = e
  for (const item of source.choices) {
    if (item.kind !== 'element' || item.start >= end || item.end <= start) continue
    start = Math.min(start, item.start)
    end = Math.max(end, item.end)
  }

  const expandedSection = source.choices.find(
    (c) => c.kind === 'section' && start === c.start && end === c.end,
  )
  if (expandedSection) return bind('section', start, end, cleanName(expandedSection.label, title))

  const headingMatch = /^ {0,3}#{1,6}\s+(.+?)\s*$/.exec(lines[start])
  const suggestedName = headingMatch ? cleanName(headingMatch[1].replace(/\s+#+$/, ''), title) : title
  return bind('range', start, end, suggestedName)
}
