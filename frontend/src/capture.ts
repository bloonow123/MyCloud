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
  range?: { start: number; end: number },
  makeAnchor: () => string = () => crypto.randomUUID().replaceAll('-', ''),
): PointSeed | { blank: true } {
  const normalized = source.text.replace(/\r\n?/g, '\n')
  const lines = normalized.split('\n')
  const title = cleanName(pageTitle, '未命名知识点')
  if (!range) {
    if (!normalized.trim()) {
      return {
        name: title,
        home: source.id,
        bindings: [],
        notice: '该页尚无正文，已先以学科归属建为灰点，写完保存后可补充原文依据。',
      }
    }
    const binding: Binding = {
      note: source.id,
      title: pageTitle,
      revision: source.revision,
      anchor: null,
      kind: 'page',
      start: 0,
      end: lines.length,
      state: 'ok',
    }
    return { name: title, home: null, bindings: [binding] }
  }

  let s = Math.max(0, Math.min(lines.length, range.start))
  let e = Math.max(s, Math.min(lines.length, range.end))
  while (s < e && !lines[s].trim()) s++
  while (e > s && !lines[e - 1].trim()) e--
  if (s >= e) return { blank: true }

  const section = source.choices.find(
    (c) => c.kind === 'section' && s === c.start && (e === c.start + 1 || e === c.end),
  )
  if (section) {
    const binding: Binding = {
      note: source.id,
      title: pageTitle,
      revision: source.revision,
      anchor: makeAnchor(),
      kind: 'section',
      start: section.start,
      end: section.end,
      state: 'ok',
    }
    return { name: cleanName(section.label, title), home: null, bindings: [binding] }
  }

  const element = source.choices.find(
    (c) => c.kind === 'element' && s >= c.start && e <= c.end,
  )
  if (element) {
    const binding: Binding = {
      note: source.id,
      title: pageTitle,
      revision: source.revision,
      anchor: makeAnchor(),
      kind: 'element',
      start: element.start,
      end: element.end,
      state: 'ok',
    }
    return { name: title, home: null, bindings: [binding] }
  }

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
  if (expandedSection) {
    const binding: Binding = {
      note: source.id,
      title: pageTitle,
      revision: source.revision,
      anchor: makeAnchor(),
      kind: 'section',
      start: expandedSection.start,
      end: expandedSection.end,
      state: 'ok',
    }
    return { name: cleanName(expandedSection.label, title), home: null, bindings: [binding] }
  }

  let firstNonBlank = 0
  while (firstNonBlank < lines.length && !lines[firstNonBlank].trim()) firstNonBlank++
  let lastNonBlankEnd = lines.length
  while (lastNonBlankEnd > firstNonBlank && !lines[lastNonBlankEnd - 1].trim()) lastNonBlankEnd--

  if (start <= firstNonBlank && end >= lastNonBlankEnd) {
    const binding: Binding = {
      note: source.id,
      title: pageTitle,
      revision: source.revision,
      anchor: null,
      kind: 'page',
      start: 0,
      end: lines.length,
      state: 'ok',
    }
    return { name: title, home: null, bindings: [binding] }
  }

  const headingMatch = /^ {0,3}#{1,6}\s+(.+?)\s*$/.exec(lines[start])
  const suggestedName = headingMatch ? cleanName(headingMatch[1].replace(/\s+#+$/, ''), title) : title
  const binding: Binding = {
    note: source.id,
    title: pageTitle,
    revision: source.revision,
    anchor: makeAnchor(),
    kind: 'range',
    start,
    end,
    state: 'ok',
  }
  return { name: suggestedName, home: null, bindings: [binding] }
}
