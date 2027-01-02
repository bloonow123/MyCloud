import { EditorState, Facet, StateEffect, StateField, type Extension, type Range } from '@codemirror/state'
import { BlockWrapper, Decoration, EditorView, ViewPlugin, hoverTooltip, WidgetType, type ViewUpdate } from '@codemirror/view'
import { paragraphKeys } from './blockKeys'
import { decorateCode, fenceCursor, fenceInput } from './codeFences'
import { cellBreak, cellInput, editableTable, tableAlignment, tableCells, tableCursor } from './table'
import { syntaxTree } from '@codemirror/language'
import { GFM, parser, type MarkdownConfig } from '@lezer/markdown'
import katex from 'katex'
import { linkURL, pointMarker, structureState } from './editorStructure'
import type { SyntaxNode } from '@lezer/common'
import './live.css'

// A fence can interrupt a lazy list/quote continuation. Match the original
// line, not the previous paragraph's container or its stripped list marker.
const mathFence=/^ {0,3}\$\$\s*$/

// Let Markdown consume escapes, inline code and fences before recognizing math.
export const mathSyntax: MarkdownConfig = {
  defineNodes: ['InlineMath', 'DisplayMath', {name:'UnclosedMath',block:true}],
  // Inline parsing stops at blank lines. A standalone math fence must
  // protect those lines even when the closing delimiter is still missing.
  parseBlock: [{
    name: 'MathFence',
    endLeaf: (_cx,line) => mathFence.test(line.text),
    parse(cx,line) {
      if (!mathFence.test(line.text)) return false
      const from = cx.lineStart + line.pos
      while (cx.nextLine()) {
        if (!mathFence.test(line.text)) continue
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

const marks: Record<string, string> = {
  StrongEmphasis: 'mc-strong', Emphasis: 'mc-em', Strikethrough: 'mc-strike',
  InlineCode: 'mc-inline-code', Autolink: 'mc-link',
}

const excerptParser = parser.configure([GFM,mathSyntax])
type Definitions = ReadonlyMap<string,string>
export type LinkActions = {
  openLink:(url:string)=>void
  preview:(url:string)=>Promise<string>
  readImage:(url:string)=>Promise<string>
}

// Only text and a small set of formatting nodes are rendered; arbitrary HTML
// in a Markdown file is never inserted into the webview.
function renderInline(parent:HTMLElement, source:string, node:SyntaxNode, definitions:Definitions) {
  let offset=node.from
  for (let part=node.firstChild; part; part=part.nextSibling) {
    const {name,from,to}=part
    parent.append(source.slice(offset,from))
    const raw=source.slice(from,to)
    offset=to
    if (['EmphasisMark','StrikethroughMark','CodeMark','HeaderMark'].includes(name)) continue
    if (name==='Escape') { parent.append(raw.slice(1)); continue }
    if (name==='HTMLTag' && /^<br\s*\/?>$/i.test(raw)) { parent.append(document.createElement('br')); continue }
    const span=document.createElement('span')
    if (name==='InlineMath' || name==='DisplayMath') {
      const display=name==='DisplayMath', n=display?2:1
      span.className=display?'mc-displaymath':'mc-inlinemath'
      formula(span,raw.slice(n,-n).trim(),display)
    } else if (name==='Link') {
      const url=linkURL(part,(a,b)=>source.slice(a,b),definitions)
      const [left,right]=part.getChildren('LinkMark')
      if (!url || !left || !right) { parent.append(raw); continue }
      span.className='mc-link'
      span.dataset.url=url
      span.textContent=source.slice(left.to,right.from).replace(/\\(.)/g,'$1')
    } else if (name==='FencedCode' || name==='CodeBlock') {
      span.className='mc-inline-code'
      span.textContent=part.getChildren('CodeText').map(p=>source.slice(p.from,p.to)).join('\n')
    } else if (name==='Table') {
      span.className='mc-table'
      renderTable(span,raw,definitions)
    } else if (part.firstChild) {
      span.className=marks[name] ?? (name.startsWith('ATXHeading')?'mc-strong':'')
      renderInline(span,source,part,definitions)
    } else {
      parent.append(raw)
      continue
    }
    parent.append(span)
  }
  parent.append(source.slice(offset,node.to))
}

function renderTable(root:HTMLElement, source:string, definitions:Definitions) {
  const lines=source.split('\n')
  const alignment=tableAlignment(lines[1])
  const table=document.createElement('table')
  root.append(table)
  // Lezer omits empty cells. Match by source offset rather than column,
  // so navigation and rendering still agree after empty or escaped values.
  const content=new Map<number,SyntaxNode>()
  excerptParser.parse(source).iterate({
    enter({name,node,from}) {
      if (name==='TableCell') { content.set(from,node); return false }
    },
  })
  let offset=0
  for (const [index,line] of lines.entries()) {
    if (index!==1) {
      const row=table.insertRow()
      for (const [column,item] of tableCells(line).entries()) {
        const cell=document.createElement(index?'td':'th')
        const pos=offset+item.from
        cell.dataset.offset=String(pos)
        if (alignment[column]) cell.style.textAlign=alignment[column]
        const node=content.get(pos)
        if (node) renderInline(cell,source,node,definitions)
        else cell.textContent=item.text.replace(/\\\|/g,'|')
        row.append(cell)
      }
    }
    offset+=line.length+1
  }
}

type PreviewKind='Image'|'Table'|'InlineMath'|'DisplayMath'|'Point'
type Span={from:number;to:number}
type ImageReader=LinkActions['readImage']

// A separate zero-length widget leaves the source, cursor and undo stack
// entirely in CodeMirror while a display formula is being edited.
export class MathResult extends WidgetType {
  constructor(readonly text:string){super()}
  eq(other:MathResult){return other.text===this.text}
  toDOM(){
    const el=document.createElement('div')
    el.className='mc-displaymath mc-math-result'
    el.setAttribute('aria-label','公式预览')
    formula(el,this.text,true)
    if(el.classList.contains('mc-invalid')){
      el.textContent='公式尚未完整，暂时无法预览'
      el.removeAttribute('title')
    }
    return el
  }
}

class Preview extends WidgetType {
  constructor(readonly kind:PreviewKind,readonly raw:string,readonly read:ImageReader,
              readonly value:string, readonly definitions?:Definitions) { super() }
  eq(other:Preview) {
    return this.kind===other.kind && this.raw===other.raw && this.value===other.value &&
      this.read===other.read && this.definitions===other.definitions
  }
  toDOM(view:EditorView) {
    const root=document.createElement('span')
    root.className='mc-preview mc-'+this.kind.toLowerCase()
    let offset=1
    if (this.kind==='Image') {
      const img=document.createElement('img')
      img.alt=this.raw.slice(2,this.raw.indexOf(']'))
      img.onload=()=>view.requestMeasure()
      const failed=()=>{
        root.textContent=this.raw
        root.classList.add('mc-invalid')
        if (root.isConnected) view.requestMeasure()
      }
      img.onerror=failed
      root.append(img)
      void this.read(this.value).then(data=>{
        if (!img.isConnected) return
        if (/^data:image\/(png|gif|jpeg|webp|bmp);base64,/i.test(data)) img.src=data
        else failed()
      },failed)
      offset=2
    } else if (this.kind==='Table') {
      renderTable(root,this.raw,this.definitions!)
    } else if (this.kind==='Point') {
      root.classList.add('mc-boundary')
      if (!this.value) root.classList.add('mc-end')
      root.textContent=this.value?'◇  '+this.value:'└  结束'
    } else {
      const display=this.kind==='DisplayMath'
      offset=display?2:1
      const body=this.raw.slice(offset,-offset)
      offset+=body.length-body.trimStart().length
      formula(root,body.trim(),display)
    }
    // Resolve at click time: a widget can survive edits above it.
    root.onmousedown=event=>{
      if (event.button!==0 || view.compositionStarted || view.state.readOnly) return
      if ((event.ctrlKey||event.metaKey) && (event.target as Element).closest('[data-url]')) return
      event.preventDefault()
      const cell=(event.target as Element).closest<HTMLElement>('[data-offset]')
      const start=view.posAtDOM(root)
      const head=start+(cell?Number(cell.dataset.offset):offset)
      const anchor=event.shiftKey ? view.state.selection.main.anchor : head
      view.dispatch({selection:{anchor,head}})
      view.focus()
    }
    return root
  }
  ignoreEvent(event:Event) { return !(event.target as Element)?.closest?.('[data-url]') }
}

function linkAt(view:EditorView, pos:number) {
  const {state}=view
  for (let node:SyntaxNode|null=syntaxTree(state).resolve(pos,1);node;node=node.parent) {
    if (node.name==='Link') return linkURL(node,(a,b)=>state.sliceDoc(a,b),state.field(structureState).definitions)
  }
}

// Use the source range in raw mode and decorated anchors in live/read modes.
// Preview text is fetched only on demand. The source document never contains it.
export function linkNavigation(actions:LinkActions) {
  return [
    EditorView.domEventHandlers({
      mousedown(event,view) {
        if (event.button!==0 || view.compositionStarted || (!view.state.readOnly && !event.ctrlKey && !event.metaKey)) return false
        const target=(event.target as Element).closest<HTMLElement>('[data-url]')
        const pos=target?null:view.posAtCoords({x:event.clientX,y:event.clientY})
        const url=target?.dataset.url || (pos==null?undefined:linkAt(view,pos))
        if (!url) return false
        event.preventDefault()
        actions.openLink(url)
        return true
      },
    }),
    hoverTooltip(async(view,pos,side)=>{
      const url=linkAt(view,side===-1?Math.max(0,pos-1):pos)
      if (!url || /^[a-z][a-z0-9+.-]*:/i.test(url)) return null
      const doc=view.state.doc
      let text:string
      try { text=await actions.preview(url) }
      catch { return null }
      if (!text || view.state.doc!==doc) return null
      return {
        pos,above:true,
        create() {
          const dom=document.createElement('div')
          dom.className='mc-tooltip'
          const title=document.createElement('div')
          title.textContent=url
          const body=document.createElement('div')
          const excerpt=text.length>3000?text.slice(0,3000)+'…':text
          renderInline(body,excerpt,excerptParser.parse(excerpt).topNode,new Map())
          dom.append(title,body)
          return {dom}
        },
      }
    },{hoverTime:380,hideOnChange:true}),
  ]
}

function decorate(state:EditorState, span:Span, read:ImageReader) {
  const {doc,selection}=state
  const definitions=state.field(structureState).definitions
  const ranges:Range<Decoration>[]=[]
  const cells:Range<Decoration>[]=[]
  const tables:Range<BlockWrapper>[]=[]
  const boundaries:Range<Decoration>[]=[]
  const active=(from:number,to:number)=>!state.readOnly && selection.ranges.some(r=>r.from<=to && r.to>=from)
  function hide(from:number,to:number) {
    if (to>from) ranges.push(Decoration.replace({}).range(from,to))
  }
  function line(pos:number,cls:string) {
    ranges.push(Decoration.line({class:cls}).range(pos))
  }
  function mark(from:number,to:number,cls:string) {
    if (to>from) ranges.push(Decoration.mark({class:cls}).range(from,to))
  }
  function preview(kind:PreviewKind,from:number,to:number,value='') {
    const block=kind!=='Point' && doc.lineAt(from).from===from && doc.lineAt(to).to===to
    const widget=new Preview(kind,doc.sliceString(from,to),read,value,kind==='Table'?definitions:undefined)
    ranges.push(Decoration.replace({widget,block}).range(from,to))
  }
  let tableEnd=-1
  syntaxTree(state).iterate({
    ...span,
    enter(ref) {
      const {name,from,to}=ref
      const marker=pointMarker(doc,name,from)
      if (marker) {
        const {row}=marker
        if (!active(row.from,row.to)) preview('Point',row.from,row.to,marker.name)
        else mark(row.from,row.to,'mc-boundary-source')
        return false
      }
      if (name==='Table' && !state.readOnly && ref.node.parent?.name==='Document') {
        tableEnd=to
        editableTable(state,ref.node,span,ranges,cells,tables)
        return
      }
      const inCell=from<tableEnd
      if (inCell && name==='HTMLTag' && /^<br\s*\/?>$/i.test(doc.sliceString(from,to))) {
        ranges.push(cellBreak.range(from,to))
        boundaries.push(boundary.range(from,to))
        return false
      }
      if (inCell && name==='Escape' && (selection.main.empty||!active(from,to))) {
        hide(from,from+1)
        boundaries.push(boundary.range(from,to))
      }
      if (name==='Table' || name==='DisplayMath' || name==='InlineMath' || name==='Image') {
        const editing=inCell
          ? selection.ranges.some(r=>r.from<to&&r.to>from&&(r.from>from||r.to<to))
          : active(from,to)
        if (editing) {
          if (name==='DisplayMath' && !inCell) {
            const first=doc.lineAt(from),last=doc.lineAt(to)
            if (!doc.sliceString(first.from,from).trim()&&!doc.sliceString(to,last.to).trim()){
              const text=doc.sliceString(from+2,to-2).trim()
              if(text)ranges.push(Decoration.widget({block:true,side:1,widget:new MathResult(text)}).range(last.to))
              for(let n=Math.max(first.number,doc.lineAt(span.from).number);n<=Math.min(last.number,doc.lineAt(span.to).number);n++){
                line(doc.line(n).from,'mc-math-source')
              }
            }
          }
          return false
        }
        if (name==='Image') {
          const url=linkURL(ref.node,(a,b)=>doc.sliceString(a,b),definitions)
          if (url && !/^(?:[a-z][a-z0-9+.-]*:|[\\/])/i.test(url)) preview(name,from,to,url)
        } else preview(name,from,to)
        return false
      }
      if (name.startsWith('ATXHeading')) {
        line(doc.lineAt(from).from,'mc-heading mc-h'+name.slice(-1))
        const editing=active(from,to)
        for (const delimiter of ref.node.getChildren('HeaderMark')) {
          if (editing) mark(delimiter.from,delimiter.to,'mc-markup')
          else {
            const space=delimiter.from===from && doc.sliceString(delimiter.to,delimiter.to+1)===' '
            hide(delimiter.from,delimiter.to+Number(space))
          }
        }
      } else if (name==='Link') {
        // A syntactic Link with no URL or definition can just be "[0,1]".
        const url=linkURL(ref.node,(a,b)=>doc.sliceString(a,b),definitions)
        if (!url) return
        const cls=url.includes('#mycloud:')?'mc-link mc-point':'mc-link'
        ranges.push(Decoration.mark({class:cls,attributes:{'data-url':url}}).range(from,to))
        if (active(from,to)) {
          for (const m of ref.node.getChildren('LinkMark')) mark(m.from,m.to,'mc-markup')
        } else {
          const [start,end]=ref.node.getChildren('LinkMark')
          if (start && end && end.from>start.to) {
            hide(start.from,start.to)
            hide(end.from,to)
            for (const escape of ref.node.getChildren('Escape')) hide(escape.from,escape.from+1)
          }
        }
      } else if (marks[name]) {
        mark(from, to, marks[name])
        const { firstChild, lastChild } = ref.node
        if (firstChild && lastChild && firstChild.from !== lastChild.from) {
          const editing=active(from,to)
          for (const m of [firstChild,lastChild]) {
            if (editing) mark(m.from,m.to,'mc-markup')
            else hide(m.from,m.to)
          }
        }
      } else if (name === 'QuoteMark' || name === 'ListMark') {
        const row = doc.lineAt(from)
        if (name === 'QuoteMark') {
          line(row.from, 'mc-quote')
          if (active(row.from,row.to)) mark(from,to,'mc-markup')
          else hide(from, to + Number(doc.sliceString(to, to + 1) === ' '))
        } else {
          line(row.from, 'mc-list')
          const bullet = !active(row.from, row.to) && /^[-*+]$/.test(doc.sliceString(from, to))
          mark(from, to, bullet ? 'mc-bullet' : 'mc-number')
        }
      } else if (name === 'FencedCode' || name === 'CodeBlock') {
        decorateCode(state,ref.node,span,ranges,boundaries)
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
  const spacing = state.facet(paragraphSpacing)
  for (const gap of paragraphGaps(state, doc.lineAt(span.from).number, doc.lineAt(span.to).number)) {
    ranges.push(spacing.range(gap.from, gap.to+1))
    boundaries.push(boundary.range(gap.from - 1, gap.to + 1))
  }
  return { decorations:Decoration.set(ranges, true), boundaries:Decoration.set(boundaries,true),
    cells:Decoration.set(cells,true),tables:BlockWrapper.set(tables,true) }
}

export class ParagraphSpace extends WidgetType {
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

// Programmatic jumps and mode changes bypass CodeMirror's motion commands.
// Keep the caret out of paragraph gaps, hidden fences and table syntax.
export function liveCursor(state:EditorState, afterInput=false) {
  const {head,empty} = state.selection.main
  if (!empty || state.selection.ranges.length!==1) return
  const n = state.doc.lineAt(head).number
  let pos=head
  for (const gap of paragraphGaps(state,n,n)) pos=gap.to+1
  const code=fenceCursor(state,pos,afterInput)
  if (code) return code
  if (pos!==head) return {anchor:pos}
  return tableCursor(state)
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


// Coalesce concurrent reads only. A subsequent read must see changed image bytes.
function coalescingReader(read:ImageReader):ImageReader {
  const pending=new Map<string,Promise<string>>()
  return url=>{
    let task=pending.get(url)
    if (!task) {
      task=read(url).finally(()=>pending.delete(url))
      pending.set(url,task)
    }
    return task
  }
}

const refresh=StateEffect.define<null>()
export function refreshImages(view:EditorView) {
  view.dispatch({effects:refresh.of(null)})
}

export function liveMarkdown(actions:LinkActions):Extension {
  const navigation=EditorView.domEventHandlers({
    beforeinput(event,view) {
      // Native multiline insertText may rebuild a decorated block and drop
      // a neighboring newline. Leave IME composition to CodeMirror.
      if (event.inputType!=='insertText'||!event.cancelable||event.isComposing||view.composing||
          !event.data||!/[\r\n]/.test(event.data)||view.state.readOnly) return false
      view.dispatch(view.state.replaceSelection(event.data),{scrollIntoView:true,userEvent:'input.type'})
      return true
    },
  })
  function build(state:EditorState,span:Span,read:ImageReader) {
    return {span,read,...decorate(state,span,read)}
  }
  const field=StateField.define<ReturnType<typeof build>>({
    create:state=>build(state,buffered(state,{from:state.selection.main.head,to:state.selection.main.head}),coalescingReader(actions.readImage)),
    update(value,tr) {
      const newWindow=tr.effects.find(e=>e.is(windowChange))
      if (newWindow) return build(tr.state,buffered(tr.state,newWindow.value),value.read)
      if (tr.effects.some(e=>e.is(refresh))) return build(tr.state,value.span,coalescingReader(actions.readImage))
      if (!tr.docChanged && !tr.selection && syntaxTree(tr.state)===syntaxTree(tr.startState) &&
          tr.state.readOnly===tr.startState.readOnly &&
          tr.state.field(structureState)===tr.startState.field(structureState) &&
          tr.state.facet(paragraphSpacing)===tr.startState.facet(paragraphSpacing)) return value
      const from=tr.changes.mapPos(value.span.from),to=tr.changes.mapPos(value.span.to,1)
      // A full-document paste must not expand the cached window to the entire note.
      if (tr.docChanged && tr.state.doc.lineAt(to).number-tr.state.doc.lineAt(from).number>300) {
        const head=tr.state.selection.main.head
        return build(tr.state,buffered(tr.state,{from:head,to:head}),value.read)
      }
      return build(tr.state,{from,to},value.read)
    },
    provide: f => [
      EditorView.decorations.from(f, value => value.decorations),
      EditorView.outerDecorations.from(f, value => value.cells),
      EditorView.blockWrappers.from(f, value => value.tables),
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
    if (!tr.selection || tr.reconfigured || tr.state.readOnly) return tr
    const selection = liveCursor(tr.state,tr.isUserEvent('input'))
    return selection ? [tr,{selection,sequential:true}] : tr
  })
  return [typingLine, field, viewport, navigation, cursor, cellInput, fenceInput(), paragraphKeys,
    EditorView.editorAttributes.of({ class: 'cm-live' })]
}
