import { EditorState, type Range, type Text } from '@codemirror/state'
import { Decoration, EditorView } from '@codemirror/view'
import { syntaxTree } from '@codemirror/language'
import type { SyntaxNode } from '@lezer/common'

// Only a parsed pair is structural. An unfinished opener must stay editable
// (including its language), and indented code has no delimiters to hide.
function closedFence(doc:Text, node:SyntaxNode) {
  if (node.name!=='FencedCode') return
  const last=node.lastChild
  if (last?.name!=='CodeMark' || last.from===node.from) return
  const open=doc.lineAt(node.from), close=doc.lineAt(last.from)
  return {open,close,empty:close.number===open.number+1}
}

function fenceAt(state:EditorState, pos:number) {
  const row=state.doc.lineAt(pos)
  let node=syntaxTree(state).resolve(row.to,-1)
  while (node.parent && node.name!=='FencedCode') node=node.parent
  return closedFence(state.doc,node)
}

const hiddenLine=Decoration.line({class:'mc-fence'})
const hiddenText=Decoration.replace({})
const edge=Decoration.mark({})

export function decorateCode(state:EditorState, node:SyntaxNode, span:{from:number;to:number},
                             ranges:Range<Decoration>[], boundaries:Range<Decoration>[]) {
  const {doc,selection}=state
  let start=doc.lineAt(node.from).number, end=doc.lineAt(node.to).number
  const fence=closedFence(doc,node)
  if (fence) {
    const {open,close,empty}=fence
    // Explicitly selecting a marker (e.g. a search hit) must reveal it.
    // Selecting an entire block or working in its body keeps it rendered.
    const selected=!state.readOnly && selection.ranges.some(r=>{
      if (r.empty || (r.from<=open.from && r.to>=close.to)) return false
      return (r.from<=open.to && r.to>open.from) || (r.from<close.to && r.to>=close.from)
    })
    if (!selected) {
      // With no body row, the opener supplies the first editable line.
      if (!empty) {
        ranges.push(hiddenLine.range(open.from))
        start++
      }
      // Immediately after typing/pasting the whole block the caret sits
      // outside it. Leave an insertion point there, not another code row.
      if (state.readOnly || !selection.main.empty || selection.main.head!==close.to) {
        ranges.push(hiddenLine.range(close.from))
      }
      end--
      ranges.push(hiddenText.range(open.from,open.to),hiddenText.range(close.from,close.to))
      boundaries.push(edge.range(Math.max(0,open.from-1),empty?open.to:open.to+1),
        edge.range(close.from-1,Math.min(doc.length,close.to+1)))
    }
  }
  const last=Math.min(end,doc.lineAt(span.to).number)
  for (let i=Math.max(start,doc.lineAt(span.from).number); i<=last; i++) {
    const cls='mc-code'+(i===start?' mc-top':'')+(i===end?' mc-bottom':'')
    ranges.push(Decoration.line({class:cls}).range(doc.line(i).from))
  }
}

export function fenceCursor(state:EditorState, pos:number, afterInput:boolean) {
  const pair=fenceAt(state,pos)
  if (!pair) return
  const {open,close,empty}=pair
  if (pos<=open.to) return {anchor:empty?open.to:open.to+1}
  if (pos>=close.from && !(afterInput && pos===close.to)) return {anchor:close.from-1}
}

// A pair with no body line and the position just after a completed block
// are visible insertion points, but text there would extend a delimiter.
function fencePrefix(state:EditorState) {
  const {head,empty}=state.selection.main
  if (!empty || state.selection.ranges.length!==1 || head!==state.doc.lineAt(head).to) return
  const pair=fenceAt(state,head)
  if (pair?.empty && head===pair.open.to) return '\n'
  if (pair && head===pair.close.to) return '\n\n'
}

const protectFences=EditorState.transactionFilter.of(tr=>{
  const state=tr.startState, {head,empty}=state.selection.main
  if (!tr.docChanged || !empty || state.selection.ranges.length!==1) return tr
  // CodeMirror normally deletes an atomic range as a unit. At an unselected
  // edge this would silently remove just one fence and reinterpret the article.
  if (tr.isUserEvent('delete')) {
    let blocked=false
    tr.changes.iterChangedRanges((from,to)=>{
      for (const pos of [from,to]) {
        const pair=fenceAt(state,pos)
        if (pair && (from<=pair.open.to || to>=pair.close.from)) blocked=true
      }
    })
    if (blocked) return []
  }
  if (tr.isUserEvent('input') && tr.changes.mapPos(head,1)>head && tr.newDoc.sliceString(head,head+1)!=='\n') {
    const insert=fencePrefix(state)
    if (insert) return [tr,{changes:{from:head,insert},sequential:true}]
  }
  return tr
})

export function fenceInput() {
  let composingLine:{doc:Text;from:number;to:number}|undefined
  const composition=EditorView.domEventHandlers({
    // Materialize the line before Chromium starts composing. Moving its
    // text node on the first update would leave the initial Pinyin in place.
    compositionstart(_event,view) {
      composingLine=undefined
      const {state}=view
      const insert=!state.readOnly && fencePrefix(state)
      if (!insert) return
      const from=state.selection.main.head, to=from+insert.length
      view.dispatch({changes:{from,insert},selection:{anchor:to},userEvent:'input.type.compose.start'})
      composingLine={doc:view.state.doc,from,to}
    },
    compositionend(event,view) {
      const line=composingLine
      composingLine=undefined
      if (!line || event.data) return
      // The final DOM deletion on cancellation may still be queued.
      queueMicrotask(()=>{
        if (view.state.selection.main.head===line.to && view.state.doc.eq(line.doc)) {
          view.dispatch({changes:{from:line.from,to:line.to},selection:{anchor:line.from},userEvent:'input.type.compose'})
        }
      })
    },
  })
  return [protectFences,composition]
}
