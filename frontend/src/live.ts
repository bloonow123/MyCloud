import { EditorState, Facet, StateEffect, StateField, type Extension, type Range } from '@codemirror/state'
import { Decoration, EditorView, keymap, ViewPlugin, WidgetType, type ViewUpdate } from '@codemirror/view'
import { isolateHistory } from '@codemirror/commands'
import { syntaxTree } from '@codemirror/language'
import { GFM, parser, type MarkdownConfig } from '@lezer/markdown'
import katex from 'katex'
import { Embed, type EmbedActions, type OpenPage, type PointNavigation } from './embeds'
import './live.css'

import { desktopCall, desktopLibrary } from './desktop/api'

// Let Markdown consume escapes, inline code and fences before recognizing math.
export const mathSyntax: MarkdownConfig = {
  defineNodes: ['InlineMath', 'DisplayMath', {name:'UnclosedMath',block:true}],
  // Inline parsing stops at blank lines. A standalone math fence must
  // protect those lines even when the closing delimiter is still missing.
  parseBlock: [{
    name: 'MathFence',
    endLeaf: (cx,line) => cx.parentType().name==='Document' && line.text.trim()==='$$',
    parse(cx,line) {
      if (cx.parentType().name!=='Document' || line.text.trim()!=='$$') return false
      const from = cx.lineStart + line.pos
      while (cx.nextLine()) {
        if (line.text.trim()!=='$$') continue
        const to = cx.lineStart + line.pos + 2
        cx.nextLine()
        cx.addElement(cx.elt('DisplayMath',from,to))
        return true
      }
      cx.addElement(cx.elt('UnclosedMath',from,cx.prevLineEnd()))
      return true
    },
  }],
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

export const imageTypes: Record<string, string> = {png:'image/png', jpg:'image/jpeg', webp:'image/webp', gif:'image/gif'}
const imagePath = /^assets\/([a-f0-9]{64}\.(?:png|jpg|webp|gif))$/
const imageReads = new Map<string, Promise<{data:string}>>()

// Pasted links and embeds may reference an existing image outside this note.
// Share only in-flight reads, never add fetched bytes to the draft's uploads.
function loadImage(img:HTMLImageElement, name:string, failed:()=>void, data?:string) {
  const prefix = 'data:' + imageTypes[name.slice(name.indexOf('.')+1)] + ';base64,'
  img.onerror = failed
  if (data !== undefined) {
    img.src = prefix + data
    return
  }
  const library = desktopLibrary.value
  const key = library + '/' + name
  let request = imageReads.get(key)
  if (!request) {
    request = desktopCall<{data:string}>(library,'image',{name}).finally(()=>imageReads.delete(key))
    imageReads.set(key,request)
  }
  void request.then(({data})=>{
    if (img.isConnected) img.src = prefix + data
  },()=>{
    if (img.isConnected) failed()
  })
}

class Preview extends WidgetType {
  constructor(readonly kind: PreviewKind, readonly raw: string, readonly image = '', readonly data?: string) { super() }

  eq(other: Preview) {
    return this.kind === other.kind && this.raw === other.raw && this.data === other.data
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
      loadImage(img, this.image, () => {
        root.textContent = this.raw
        root.classList.add('mc-invalid')
        view.requestMeasure()
      }, this.data)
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

type LookupImage = (name: string) => string | undefined
type Span = { from: number; to: number }

const marks: Record<string, string> = {
  StrongEmphasis: 'mc-strong', Emphasis: 'mc-em', Strikethrough: 'mc-strike',
  InlineCode: 'mc-inline-code', Autolink: 'mc-link',
}

const pageURL = /^([a-z][a-z0-9_-]{0,63})\.md(?:#mc-([a-f0-9]{32}))?$/
const pointURL = /^mc:([a-f0-9-]{36})\/([a-f0-9-]{36})$/

class PointLabel extends WidgetType {
  constructor(readonly id:string,readonly label:string,readonly muted:boolean) { super() }
  eq(other:PointLabel) { return this.id===other.id && this.label===other.label && this.muted===other.muted }
  toDOM() {
    const text=document.createElement('span')
    text.className='mc-link mc-point'+(this.muted?' mc-grey':'')
    text.dataset.pointId=this.id
    text.textContent=this.label
    text.title='Ctrl / ⌘ + 点击打开知识点'
    return text
  }
  ignoreEvent() { return false }
}

const excerptParser = parser.configure([GFM,mathSyntax])

// Reuse the same Markdown grammar without creating nested editors. Only
// backend-provided embed nodes may expand; unknown HTML stays literal text.
function renderExcerpt(root:HTMLElement, text:string, open:OpenPage, points:PointNavigation) {
  const block = document.createElement('div')
  block.className = 'mc-embed-text'
  root.append(block)
  if (text.length > 120000) {
    block.textContent = text
    return
  }
  const tree = excerptParser.parse(text)
  type Node = typeof tree.topNode
  function render(parent:HTMLElement, node:Node) {
    const { name, from, to } = node
    const raw = () => text.slice(from,to)
    if (['EmphasisMark','StrikethroughMark','HeaderMark','CodeMark'].includes(name)) return
    if (name === 'Escape') return parent.append(raw().slice(1))
    if (name === 'Link' || name === 'Image') {
      const url = node.getChild('URL')
      const [start,end] = node.getChildren('LinkMark')
      if (!url || !start || !end) return parent.append(raw())
      const path = text.slice(url.from,url.to)
      const label = text.slice(start.to,end.from).replace(/\\(.)/g,'$1')
      const page = pageURL.exec(path), target=pointURL.exec(path)?.[2]
      if (name === 'Link' && (page || target)) {
        const link = document.createElement('button')
        link.type = 'button'
        link.className = 'mc-link'
        link.textContent = target ? points.resolve(target)?.name ?? label : label
        link.onclick = ()=>target ? points.open(target) : open(page![1],page![2])
        return parent.append(link)
      }
      const image = name === 'Image' && imagePath.exec(path)
      if (image) {
        const img = document.createElement('img')
        img.alt = label
        img.loading = 'lazy'
        loadImage(img,image[1],()=>img.replaceWith('图片无法加载：'+label))
        return parent.append(img)
      }
      return parent.append(raw())
    }
    const span = document.createElement('span')
    if (name === 'InlineMath' || name === 'DisplayMath') {
      const display = name==='DisplayMath'
      const n = display ? 2 : 1
      span.className = display ? 'mc-displaymath' : 'mc-inlinemath'
      formula(span,raw().slice(n,-n).trim(),display)
    } else if (name==='Table') {
      span.className = 'mc-table'
      renderTable(span,raw())
    } else if (name==='FencedCode' || name==='CodeBlock') {
      span.className = 'mc-embed-code'
      span.textContent = node.getChildren('CodeText').map(c=>text.slice(c.from,c.to)).join('\n')
    } else if (node.firstChild) {
      span.className = name.startsWith('ATXHeading') ? 'mc-embed-heading' : (marks[name] || '')
      let at = from
      for (let child:Node|null = node.firstChild; child; child=child.nextSibling) {
        const gap = text.slice(at,child.from)
        span.append(name==='Document' ? gap.replace(/\n(?:[ \t]*\n){2,}/g,'\n\n') : gap)
        render(span,child)
        at = child.to
      }
      span.append(text.slice(at,to))
    } else return parent.append(raw())
    parent.append(span)
  }
  render(block,tree.topNode)
}

function decorate(state: EditorState, span: Span, imageData: LookupImage, actions:EmbedActions) {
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
        let image = ''
        if (name === 'Image') {
          const path = ref.node.getChild('URL')
          if (!path) return false
          const match = imagePath.exec(doc.sliceString(path.from, path.to))
          if (!match) return false
          image = match[1]
        }
        const block = doc.lineAt(from).from === from && doc.lineAt(to).to === to
        const widget = new Preview(name, doc.sliceString(from, to), image, image ? imageData(image) : undefined)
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
        const path=doc.sliceString(url.from,url.to)
        const page=pageURL.exec(path)
        const target=pointURL.exec(path)?.[2]
        const point=target && actions.points.resolve(target)
        const binding=point && point.binding?.state==='ok' ? point.binding : null
        const row=doc.lineAt(from)
        if ((page || binding) && to <= row.to && /^ {0,3}$/.test(doc.sliceString(row.from,from))
            && /^[ \t]*$/.test(doc.sliceString(to,row.to))
            && doc.sliceString(url.to,to)===' "mc:embed")'
            && !selection.ranges.some(r=>r.from < row.to && r.to > row.from)) {
          const widget = new Embed(row.text,page ? page[1] : binding!.note,
            page ? page[2] || null : binding!.anchor,actions,point || undefined)
          ranges.push(Decoration.replace({widget,block:true}).range(row.from,row.to))
          return false
        }
        if (target) {
          if (point && !active(from,to)) {
            const widget=new PointLabel(point.id,point.name,!binding)
            ranges.push(Decoration.replace({widget}).range(from,to))
          } else {
            const attributes={'data-point-id':target,title:point ? point.name+' · Ctrl / ⌘ + 点击打开' : '知识待核对'}
            ranges.push(Decoration.mark({class:'mc-link mc-point',attributes}).range(from,to))
          }
          return false
        }
        const attributes = page ? { 'data-page-id':page[1], 'data-anchor':page[2] || '', title:'Ctrl / ⌘ + 点击打开页面' } : undefined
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
  // Use the same separators for layout and for cursor/selection movement.
  // Include the terminating LF so CodeMirror can reconstruct whitespace
  // from the editable DOM after multiline input. The next line, even if
  // empty, must remain outside the widget. Delete both LFs as a unit.
  const boundaries: Range<Decoration>[] = []
  const spacing = state.facet(paragraphSpacing)
  for (const gap of paragraphGaps(state, doc.lineAt(span.from).number, doc.lineAt(span.to).number)) {
    ranges.push(spacing.range(gap.from, gap.to+1))
    boundaries.push(boundary.range(gap.from - 1, gap.to + 1))
  }
  return { decorations:Decoration.set(ranges, true), boundaries:Decoration.set(boundaries) }
}

class ParagraphSpace extends WidgetType {
  constructor(readonly height:number) { super() }
  eq(other:ParagraphSpace) { return this.height===other.height }
  get estimatedHeight() { return this.height }
  toDOM() {
    const space = document.createElement('div')
    space.className = 'mc-paragraph-gap'
    space.style.height = this.estimatedHeight + 'px'
    space.setAttribute('aria-hidden','true')
    return space
  }
  ignoreEvent() { return false }
}

// The height estimate for off-screen paragraphs must match the visible widget.
export const paragraphSpacing = Facet.define<number,Decoration>({
  combine: ([height])=>Decoration.replace({block:true, inclusiveEnd:false, widget:new ParagraphSpace(height)}),
})
const boundary = Decoration.mark({})

// "A\n\n\nB" may mean either "A↵|¶B" or "A¶|↵B". Remember the empty
// line created by the edit, not the moving cursor, until text changes again.
const typingLine = StateField.define<number>({
  create:()=>-1,
  update(previous,tr) {
    if (!tr.docChanged) return previous
    const {head,empty} = tr.newSelection.main
    if (!empty) return -1
    const row = tr.newDoc.lineAt(head)
    return row.length===0 ? row.from : -1
  },
})

// Pair line breaks only at Markdown document level. Counting from the next
// paragraph leaves a lone soft break (Shift+Enter before a gap) editable.
// Look past the viewport edge so scrolling can't change the pairing.
function* paragraphGaps(state:EditorState, first:number, last:number) {
  const { doc } = state
  const tree = syntaxTree(state)
  const typing = state.field(typingLine,false)
  function blank(n:number) {
    const row = doc.line(n)
    return row.from!==typing && row.from<=tree.length &&
      /^[ \t]*$/.test(row.text) && tree.resolve(row.from,1).name==='Document'
  }
  const limit = Math.min(last, doc.lines-1)
  for (let n=Math.max(2,first); n<=limit; n++) {
    if (!blank(n)) continue
    let end = n
    while (end+1 < doc.lines && blank(end+1)) end++
    for (let gap=n+(end-n)%2; gap<=Math.min(end,limit); gap+=2) yield doc.line(gap)
    n=end
  }
}

// Direct programmatic jumps and a switch from source mode don't go through
// CodeMirror's motion commands. Keep a cursor out of the spacer in those cases.
export function liveCursor(state:EditorState) {
  const {head,empty} = state.selection.main
  if (!empty || state.selection.ranges.length!==1) return
  const n = state.doc.lineAt(head).number
  for (const gap of paragraphGaps(state,n,n)) return {anchor:gap.to+1}
}

function newParagraph(view:EditorView) {
  const { state } = view
  const { head, empty } = state.selection.main
  if (view.composing || !empty || state.selection.ranges.length!==1) return false
  const row = state.doc.lineAt(head)
  const tree = syntaxTree(state)
  if (head>tree.length) return false
  // Structural blocks keep their own Enter rules. A blank editable paragraph
  // is still a paragraph, including the one at the end of the document.
  // At an empty final line, only the preceding side knows about an open fence.
  let node = tree.resolve(head, head===row.from && row.length ? 1 : -1)
  while (node.parent && node.parent.name!=='Document') {
    if (node.name==='DisplayMath') return false
    node = node.parent
  }
  if (!row.text.trim()) {
    if (node.name!=='Document' || (row.number>1 && state.doc.line(row.number-1).text.trim())) return false
  } else if (node.name!=='Paragraph' || (head===row.to && /(?: {2}|\\)$/.test(row.text))) return false
  view.dispatch({
    changes:{from:head,insert:'\n\n'}, selection:{anchor:head+2}, scrollIntoView:true,
    userEvent:'input.paragraph', annotations:isolateHistory.of('full'),
  })
  return true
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

export function refreshPointLinks(view:EditorView) {
  view.dispatch({effects:windowChange.of(view.viewport)})
}

export function liveMarkdown(imageData: LookupImage, openPage:OpenPage, repair:EmbedActions['repair'],
                            warn:EmbedActions['warn'], confirm:EmbedActions['confirm'], points:PointNavigation): Extension {
  const actions:EmbedActions = {open:openPage,points,repair,warn,confirm,render:renderExcerpt}
  const navigation = EditorView.domEventHandlers({
    beforeinput(event, view) {
      // Native multiline insertText can reconstruct the whole contenteditable
      // subtree, dropping breaks next to block previews. Apply the supplied
      // text to the Markdown selection instead. Leave IME and paste to CM.
      if (event.inputType!=='insertText' || !event.cancelable || event.isComposing || view.composing
          || !event.data || !/[\r\n]/.test(event.data) || view.state.readOnly) return false
      view.dispatch(view.state.replaceSelection(event.data), {scrollIntoView:true, userEvent:'input.type'})
      return true
    },
    mousedown(event, view) {
      if (event.button !== 0 || !(event.ctrlKey || event.metaKey) || view.compositionStarted) return false
      const link = (event.target as Element).closest<HTMLElement>('.mc-link[data-page-id], .mc-link[data-point-id]')
      if (!link) return false
      event.preventDefault()
      if (link.dataset.pointId) points.open(link.dataset.pointId)
      else openPage(link.dataset.pageId!,link.dataset.anchor || undefined)
      return true
    },
  })
  function build(state: EditorState, span: Span) {
    return { span, ...decorate(state, span, imageData, actions) }
  }
  const field = StateField.define<ReturnType<typeof build>>({
    create: state => build(state, buffered(state, { from: 0, to: 0 })),
    update(value, tr) {
      const newWindow = tr.effects.find(e => e.is(windowChange))
      if (newWindow) return build(tr.state, buffered(tr.state, newWindow.value))
      if (!tr.docChanged && !tr.selection && syntaxTree(tr.state) === syntaxTree(tr.startState) &&
          tr.state.facet(paragraphSpacing)===tr.startState.facet(paragraphSpacing)) return value
      const from = tr.changes.mapPos(value.span.from), to = tr.changes.mapPos(value.span.to, 1)
      // A full-document paste must not expand the cached window to the entire note.
      if (tr.docChanged && tr.state.doc.lineAt(to).number - tr.state.doc.lineAt(from).number > 300) {
        const head = tr.state.selection.main.head
        return build(tr.state, buffered(tr.state, { from: head, to: head }))
      }
      return build(tr.state, { from, to })
    },
    provide: f => [
      EditorView.decorations.from(f, value => value.decorations),
      EditorView.atomicRanges.of(view => view.state.field(f).boundaries),
    ],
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
  const cursor = EditorState.transactionFilter.of(tr=>{
    if (!tr.selection || tr.reconfigured) return tr
    const selection = liveCursor(tr.state)
    return selection ? [tr,{selection,sequential:true}] : tr
  })
  return [typingLine, field, viewport, navigation, cursor, keymap.of([{key:'Enter',run:newParagraph}]),
    EditorView.editorAttributes.of({ class: 'cm-live' })]
}
