import { EditorState, StateEffect, StateField, type Extension, type Range } from '@codemirror/state'
import { Decoration, EditorView, ViewPlugin, WidgetType, type ViewUpdate } from '@codemirror/view'
import { syntaxTree } from '@codemirror/language'
import type { MarkdownConfig } from '@lezer/markdown'
import katex from 'katex'
import './live.css'

// Let Markdown consume escapes, inline code and fences before recognizing math.
export const mathSyntax: MarkdownConfig = {
  defineNodes: ['InlineMath', 'DisplayMath'],
  parseInline: [{
    name: 'Math',
    parse(cx, next, pos) {
      if (next !== 36) return -1
      const display = cx.char(pos + 1) === 36
      const start = pos + (display ? 2 : 1)
      if (!display && /\s/.test(cx.slice(start, start + 1))) return -1
      for (let i = start; i < cx.end; i++) {
        const c = cx.char(i)
        if (c === 92) { i++; continue }
        if (c === 10 && !display) break
        if (c !== 36) continue
        if (display && cx.char(i + 1) !== 36) continue
        if (!display && (/\s/.test(cx.slice(i - 1, i)) || /\d/.test(cx.slice(i + 1, i + 2)))) break
        if (i > start) return cx.addElement(cx.elt(display ? 'DisplayMath' : 'InlineMath', pos, i + (display ? 2 : 1)))
        break
      }
      return -1
    },
  }],
}

function formula(el: HTMLElement, text: string, displayMode: boolean) {
  try {
    katex.render(text, el, { displayMode, trust: false, maxExpand: 500, maxSize: 20, strict: 'ignore' })
  } catch {
    el.classList.add('mc-invalid')
    el.textContent = text
    el.title = '公式暂时无法显示，点击修改'
  }
}

function renderTable(root: HTMLElement, source: string) {
  const lines = source.split('\n')
  const cells = (row: string) => row.trim().replace(/^\||(?<!\\)\|$/g, '').split(/(?<!\\)\|/)
  const alignment = cells(lines[1]).map(value => {
    const s = value.trim()
    return s.endsWith(':') ? (s.startsWith(':') ? 'center' : 'right') : 'left'
  })
  const table = document.createElement('table')
  root.append(table)
  let offset = 0
  for (const [index, line] of lines.entries()) {
    if (index !== 1) {
      const row = table.insertRow()
      let pos = 0
      for (const [column, item] of cells(line).entries()) {
        const cell = document.createElement(index ? 'td' : 'th')
        const value = item.trim().replace(/\\\|/g, '|')
        const start = line.indexOf(item, pos)
        pos = start + item.length + 1
        cell.dataset.offset = String(offset + start + item.length - item.trimStart().length)
        cell.style.textAlign = alignment[column] || 'left'
        if (/^\$[^$]+\$$/.test(value)) formula(cell, value.slice(1, -1), false)
        else cell.textContent = value
        row.append(cell)
      }
    }
    offset += line.length + 1
  }
}

type PreviewKind = 'Image' | 'Table' | 'InlineMath' | 'DisplayMath'

class Preview extends WidgetType {
  constructor(readonly kind: PreviewKind, readonly raw: string, readonly url = '') { super() }

  eq(other: Preview) {
    return this.kind === other.kind && this.raw === other.raw && this.url === other.url
  }

  toDOM(view: EditorView) {
    const root = document.createElement('span')
    root.className = 'mc-preview mc-' + this.kind.toLowerCase()
    root.title = '点击编辑源码'
    let offset = 1
    if (this.kind === 'Image') {
      const img = document.createElement('img')
      img.alt = this.raw.slice(2, this.raw.indexOf(']'))
      img.onload = () => view.requestMeasure()
      img.onerror = () => {
        root.textContent = this.raw
        root.classList.add('mc-invalid')
        view.requestMeasure()
      }
      img.src = this.url
      root.append(img)
      offset = 2
    } else if (this.kind === 'Table') {
      renderTable(root, this.raw)
    } else {
      const display = this.kind === 'DisplayMath'
      offset = display ? 2 : 1
      const body = this.raw.slice(offset, -offset)
      offset += body.length - body.trimStart().length
      formula(root, body.trim(), display)
    }
    // Widgets may be reused after text was inserted above them. Resolve on click.
    root.onmousedown = event => {
      if (event.button !== 0 || view.compositionStarted) return
      event.preventDefault()
      const cell = (event.target as Element).closest<HTMLElement>('[data-offset]')
      const head = view.posAtDOM(root) + (cell ? Number(cell.dataset.offset) : offset)
      const anchor = event.shiftKey ? view.state.selection.main.anchor : head
      view.dispatch({ selection: { anchor, head } })
      view.focus()
    }
    return root
  }
}

type AssetUrl = (path: string) => string | null
type Span = { from: number; to: number }

const marks: Record<string, string> = {
  StrongEmphasis: 'mc-strong', Emphasis: 'mc-em', Strikethrough: 'mc-strike',
  InlineCode: 'mc-inline-code', Autolink: 'mc-link',
}

function decorate(state: EditorState, span: Span, assetUrl: AssetUrl) {
  const { doc, selection } = state
  const ranges: Range<Decoration>[] = []
  const active = (from: number, to: number) => selection.ranges.some(r => r.from <= to && r.to >= from)
  function hide(from: number, to: number) {
    if (to > from) ranges.push(Decoration.replace({}).range(from, to))
  }
  function line(pos: number, cls: string) {
    ranges.push(Decoration.line({ class: cls }).range(pos))
  }
  function mark(from: number, to: number, cls: string) {
    if (to > from) ranges.push(Decoration.mark({ class: cls }).range(from, to))
  }
  syntaxTree(state).iterate({
    ...span,
    enter(ref) {
      const { name, from, to } = ref
      if (name === 'Table' || name === 'DisplayMath' || name === 'InlineMath' || name === 'Image') {
        if (active(from, to)) return false
        let url = ''
        if (name === 'Image') {
          const path = ref.node.getChild('URL')
          if (!path) return false
          url = assetUrl(doc.sliceString(path.from, path.to)) || ''
          if (!url) return false
        }
        const block = doc.lineAt(from).from === from && doc.lineAt(to).to === to
        const widget = new Preview(name, doc.sliceString(from, to), url)
        ranges.push(Decoration.replace({ widget, block }).range(from, to))
        return false
      }
      if (name.startsWith('ATXHeading')) {
        line(doc.lineAt(from).from, 'mc-heading mc-h' + name.slice(-1))
        if (!active(from, to)) {
          for (const delimiter of ref.node.getChildren('HeaderMark')) {
            const space = delimiter.from === from && doc.sliceString(delimiter.to, delimiter.to + 1) === ' '
            hide(delimiter.from, delimiter.to + Number(space))
          }
        }
      } else if (name === 'Link') {
        // Lezer also emits Link for unmatched reference labels such as [0, 1].
        const url = ref.node.getChild('URL')
        if (!url) return
        const page = /^([a-z][a-z0-9_-]{0,63})\.md$/.exec(doc.sliceString(url.from, url.to))
        const attributes = page ? { 'data-page-id': page[1], title: 'Ctrl / ⌘ + 点击打开页面' } : undefined
        ranges.push(Decoration.mark({ class: 'mc-link', attributes }).range(from, to))
        if (active(from, to)) return
        const [start, end] = ref.node.getChildren('LinkMark')
        if (start && end && end.from > start.to) {
          hide(start.from, start.to)
          hide(end.from, to)
          for (const escape of ref.node.getChildren('Escape')) hide(escape.from, escape.from + 1)
        }
      } else if (marks[name]) {
        mark(from, to, marks[name])
        if (active(from, to)) return
        const { firstChild, lastChild } = ref.node
        if (firstChild && lastChild && firstChild.from !== lastChild.from) {
          hide(firstChild.from, firstChild.to)
          hide(lastChild.from, lastChild.to)
        }
      } else if (name === 'QuoteMark' || name === 'ListMark') {
        const row = doc.lineAt(from)
        if (name === 'QuoteMark') {
          line(row.from, 'mc-quote')
          if (!active(row.from, row.to)) hide(from, to + Number(doc.sliceString(to, to + 1) === ' '))
        } else {
          const bullet = !active(row.from, row.to) && /^[-*+]$/.test(doc.sliceString(from, to))
          mark(from, to, bullet ? 'mc-bullet' : 'mc-number')
        }
      } else if (name === 'FencedCode' || name === 'CodeBlock') {
        const start = doc.lineAt(from).number, end = doc.lineAt(to).number
        const last = Math.min(end, doc.lineAt(span.to).number)
        for (let i = Math.max(start, doc.lineAt(span.from).number); i <= last; i++) {
          line(doc.line(i).from, 'mc-code' + (i === start ? ' mc-top' : '') + (i === end ? ' mc-bottom' : ''))
        }
        if (!active(from, to)) {
          for (const delimiter of ref.node.getChildren('CodeMark')) hide(delimiter.from, delimiter.to)
        }
        return false
      } else if (name === 'HorizontalRule' && !active(from, to)) {
        line(doc.lineAt(from).from, 'mc-rule')
        hide(from, to)
      }
    },
  })
  return Decoration.set(ranges, true)
}

// Multiline replacements must be supplied directly by a state field, not a
// viewport decoration callback. Keep a window buffered on both sides of the view.
const windowChange = StateEffect.define<Span>()
function buffered(state: EditorState, { from, to }: Span) {
  const doc = state.doc
  return {
    from: doc.line(Math.max(1, doc.lineAt(from).number - 60)).from,
    to: doc.line(Math.min(doc.lines, doc.lineAt(to).number + 60)).to,
  }
}

export function liveMarkdown(assetUrl: AssetUrl, openPage: (id: string) => void): Extension {
  const navigation = EditorView.domEventHandlers({
    mousedown(event, view) {
      if (event.button !== 0 || !(event.ctrlKey || event.metaKey) || view.compositionStarted) return false
      const link = (event.target as Element).closest<HTMLElement>('.mc-link[data-page-id]')
      if (!link) return false
      event.preventDefault()
      openPage(link.dataset.pageId!)
      return true
    },
  })
  function build(state: EditorState, span: Span) {
    return { span, decorations: decorate(state, span, assetUrl) }
  }
  const field = StateField.define<ReturnType<typeof build>>({
    create: state => build(state, buffered(state, { from: 0, to: 0 })),
    update(value, tr) {
      const newWindow = tr.effects.find(e => e.is(windowChange))
      if (newWindow) return build(tr.state, buffered(tr.state, newWindow.value))
      if (!tr.docChanged && !tr.selection && syntaxTree(tr.state) === syntaxTree(tr.startState)) return value
      const from = tr.changes.mapPos(value.span.from), to = tr.changes.mapPos(value.span.to, 1)
      // A full-document paste must not expand the cached window to the entire note.
      if (tr.docChanged && tr.state.doc.lineAt(to).number - tr.state.doc.lineAt(from).number > 300) {
        const head = tr.state.selection.main.head
        return build(tr.state, buffered(tr.state, { from: head, to: head }))
      }
      return build(tr.state, { from, to })
    },
    provide: f => EditorView.decorations.from(f, value => value.decorations),
  })
  const viewport = ViewPlugin.fromClass(class {
    frame = 0
    constructor(view: EditorView) { this.sync(view) }
    update(update: ViewUpdate) {
      if (update.viewportChanged || update.docChanged) this.sync(update.view)
    }
    sync(view: EditorView) {
      const { from, to } = view.state.field(field).span
      if (this.frame || (view.viewport.from >= from && view.viewport.to <= to)) return
      this.frame = requestAnimationFrame(() => {
        this.frame = 0
        view.dispatch({ effects: windowChange.of(view.viewport) })
      })
    }
    destroy() { cancelAnimationFrame(this.frame) }
  })
  return [field, viewport, navigation, EditorView.editorAttributes.of({ class: 'cm-live' })]
}
