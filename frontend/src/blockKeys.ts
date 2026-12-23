import { Prec, type ChangeSpec } from '@codemirror/state'
import { EditorView, keymap } from '@codemirror/view'
import { isolateHistory } from '@codemirror/commands'
import { syntaxTree } from '@codemirror/language'

function paragraphEdit(view:EditorView, changes:ChangeSpec, anchor:number) {
  const tr = view.state.update({
    changes, selection:{anchor}, scrollIntoView:true,
    userEvent:'input.paragraph', annotations:isolateHistory.of('full'),
  })
  // History normally derives the redo cursor from the edit. Record a jump
  // past a preserved fence (or into a table cell) in the same view update.
  if (tr.docChanged && tr.changes.mapPos(view.state.selection.main.head,1)!==anchor) {
    view.dispatch([tr,tr.state.update({selection:tr.newSelection})])
  } else view.dispatch(tr)
  return true
}

// The toolbar may already have added an editable paragraph after the block.
// Reuse it, but never land in the next paragraph's text.
function leaveBlock(view:EditorView, end:number, from=end) {
  const tail = view.state.doc.sliceString(end,end+4)
  const spare = tail==='\n\n' || tail==='\n\n\n\n'
  const gap = spare ? '' : tail==='\n' ? '\n' : '\n\n'
  return paragraphEdit(view,{from,to:end,insert:gap},from+2)
}

const headingPrefix = /^ {0,3}#{1,6}[ \t]+/

// Empty cells aren't emitted as syntax nodes. Keep their source offsets
// and padding so a click, Enter and Tab all agree on the same columns.
export function tableCells(line:string) {
  const row=line.trim()
  let pos=line.length-line.trimStart().length+Number(row.startsWith('|'))
  return row.replace(/^\||(?<!\\)\|$/g,'').split(/(?<!\\)\|/).map(raw=>{
    const text=raw.trim()
    const from=pos+(text ? raw.length-raw.trimStart().length : Math.floor(raw.length/2))
    const end=pos+raw.length
    pos=end+1
    return {from,end,text}
  })
}

function tableKey(view:EditorView, key:'Enter'|'Tab'|'BackTab'|'newRow'|'break') {
  const {state}=view
  const {doc,selection}=state
  const {from,to,head,empty}=selection.main
  if (state.readOnly || view.compositionStarted || selection.ranges.length!==1) return false
  const row=doc.lineAt(head)
  if (from<row.from || to>row.to) return false
  const tree=syntaxTree(state)
  if (row.to>tree.length) return false
  let node=tree.resolve(row.from+row.text.trimEnd().length,-1)
  while (node.parent && node.parent.name!=='Document') node=node.parent
  if (node.name==='Paragraph' && key==='Enter' && empty && head===row.to &&
      /^\s*\|.*(?<!\\)\|\s*$/.test(row.text) && node.from>=row.from) {
    const cells=tableCells(row.text)
    if (cells.length<2) return false
    const delimiter='\n|'+' --- |'.repeat(cells.length)
    const after=doc.sliceString(head,head+2)
    const insert=delimiter+'\n|'+'  |'.repeat(cells.length)+(after.length && after!=='\n\n' ? '\n' : '')
    return paragraphEdit(view,{from:head,insert},head+delimiter.length+3)
  }
  if (node.name!=='Table') return false
  const cells=tableCells(row.text)
  const top=doc.lineAt(node.from).number, bottom=doc.lineAt(node.to).number
  const column=cells.findIndex(c=>head<=row.from+c.end)
  const index=column<0 ? cells.length-1 : column
  const divider=top+1
  if (key==='break') {
    // Navigating selects a cell for typing. A break must not erase it
    // or turn the alignment row into two malformed Markdown rows.
    if (row.number===divider) return true
    const cell=cells[index]
    const at=row.from+Math.max(cell.from,Math.min(to-row.from,cell.end))
    return paragraphEdit(view,{from:at,insert:'<br />'},at+6)
  }
  // Move without editing an occupied cell. Selecting just its contents
  // makes a second navigation key safe and typing replace only the value.
  let target=row.number, col=index
  if (key==='Enter') target=row.number===top ? top+2 : row.number+1
  if (key==='Tab') {
    col=(index+1)%cells.length
    if (!col) target=row.number===top ? top+2 : row.number+1
  }
  if (key==='BackTab') {
    col=index-1
    if (col<0) {
      if (row.number===top) return true
      target=row.number===top+2 ? top : row.number-1
      col=Infinity
    }
  }
  if (key==='newRow' || (target>bottom && (key==='Tab' || bottom===divider))) {
    const width=tableCells(doc.line(top).text).length
    const at=doc.line(Math.max(row.number,divider)).to
    return paragraphEdit(view,{from:at,insert:'\n|'+'  |'.repeat(width)},at+3)
  }
  if (target>bottom) {
    if (node.to>=tree.length && tree.length<doc.length) return false
    // Never land before the syntax marker of a following heading or list.
    if (node.nextSibling && node.nextSibling.name!=='Paragraph') return leaveBlock(view,row.to)
    const after=doc.sliceString(row.to,row.to+2)
    if (after!=='\n\n') {
      const insert=after.startsWith('\n') ? '\n' : '\n\n'
      return paragraphEdit(view,{from:row.to,insert},row.to+2)
    }
    view.dispatch({selection:{anchor:row.to+2},scrollIntoView:true})
    return true
  }
  const line=doc.line(target)
  const values=target===row.number ? cells : tableCells(line.text)
  const cell=values[Math.min(col,values.length-1)]
  const anchor=line.from+cell.from
  view.dispatch({selection:{anchor,head:anchor+cell.text.length},scrollIntoView:true})
  return true
}

function demoteHeading(view:EditorView) {
  const {state} = view
  const {head,empty} = state.selection.main
  if (state.readOnly || view.compositionStarted || !empty || state.selection.ranges.length!==1) return false
  const row = state.doc.lineAt(head)
  const prefix = headingPrefix.exec(row.text)?.[0]
  if (!prefix || head!==row.from+prefix.length) return false
  const node = syntaxTree(state).resolve(head,-1)
  if (!node.name.startsWith('ATXHeading') || node.parent?.name!=='Document') return false
  return paragraphEdit(view,{from:row.from,to:head},row.from)
}

function newParagraph(view:EditorView, exit=false) {
  const { state } = view
  const { head, empty } = state.selection.main
  if (state.readOnly || view.compositionStarted || !empty || state.selection.ranges.length!==1) return false
  const {doc} = state
  const row = doc.lineAt(head)
  const tree = syntaxTree(state)
  if (head>tree.length) return false
  // The math fence node ends before trailing whitespace. At an empty final
  // line, only the preceding side knows about a still-open fence.
  const atEnd = head===row.to
  const pos = atEnd ? row.from+row.text.trimEnd().length : head
  let node = tree.resolve(pos, head===row.from && row.length ? 1 : -1)
  while (node.parent && node.parent.name!=='Document') {
    if (node.name==='DisplayMath' && node.parent.name==='Paragraph' && node.parent.parent?.name==='Document'
        && node.from===doc.lineAt(node.from).from && node.to===doc.lineAt(node.to).to) break
    if (node.name==='DisplayMath' && pos<node.to) return false
    node = node.parent
  }
  if (node.name==='FencedCode' || node.name==='DisplayMath' || node.name==='UnclosedMath') {
    // Blank lines are valid code and math. Only Ctrl+Enter leaves the inside
    // of a fence. Never skip over unparsed text to guess where a fence ends.
    const end = doc.lineAt(node.to).to
    const closed = node.name==='DisplayMath' || node.lastChild?.name==='CodeMark' && node.lastChild.from>node.from
    if (closed) return exit || atEnd && row.to===end ? leaveBlock(view,end) : false
    const open = doc.lineAt(node.from)
    const fence = node.name==='UnclosedMath' ? open.text.trimEnd() : doc.sliceString(open.from,node.firstChild!.to)
    if (exit && row.number===doc.lines) {
      return paragraphEdit(view,{from:row.to,insert:'\n'+fence+'\n\n'},row.to+fence.length+3)
    }
    if (!exit && atEnd && row.number===open.number && tree.length===doc.length) {
      const tail = doc.sliceString(head,head+2)
      const gap = tail==='\n\n' ? '' : tail.startsWith('\n') ? '\n' : '\n\n'
      return paragraphEdit(view,{from:head,insert:'\n\n'+fence+gap},head+1)
    }
    return false
  }
  if (exit) return false
  if (node.name==='Blockquote' && node.to===head && atEnd) {
    const marker = /^ {0,3}>/.exec(row.text)?.[0]
    if (!marker) return false
    if (node.lastChild?.name==='Paragraph') {
      const insert = '\n'+marker+'\n'+marker+' '
      return paragraphEdit(view,{from:head,insert},head+insert.length)
    }
    if (node.from>=row.from || row.text.trim()!=='>') return false
    const before = doc.line(row.number-1)
    return leaveBlock(view,row.to,before.from>node.from && before.text.trim()==='>' ? before.from-1 : before.to)
  }
  if (node.name==='BulletList' || node.name==='OrderedList') {
    // Let CodeMirror continue and renumber lists, including nested items.
    if (!atEnd || node.to!==head || node.from>=row.from || node.lastChild!.from<row.from ||
        !/^\s*(?:[-+*]|\d+[.)])\s*(?:\[ \]\s*)?$/.test(row.text)) return false
    const before = doc.line(row.number-1)
    return leaveBlock(view,row.to,before.text.trim() ? before.to : before.from-1)
  }
  if (!atEnd && node.name.startsWith('ATXHeading')) {
    const prefix = headingPrefix.exec(row.text)?.[0]
    if (!prefix) return false
    const start = row.from+prefix.length
    if (head<=start) return paragraphEdit(view,{from:row.from,insert:'\n\n'},start+2)
    return paragraphEdit(view,{from:head,insert:'\n\n'+prefix},head+2+prefix.length)
  }
  if (!row.text.trim()) {
    if (node.name!=='Document' || (row.number>1 && doc.line(row.number-1).text.trim())) return false
  } else if (node.name==='Paragraph') {
    if (atEnd && /(?: {2}|\\)$/.test(row.text)) return false
  } else {
    if (!atEnd || node.to>head || !/^(?:ATXHeading[1-6]|SetextHeading[12]|HorizontalRule)$/.test(node.name)) return false
  }
  return paragraphEdit(view,{from:head,insert:'\n\n'},head+2)
}

export const paragraphKeys=Prec.highest(keymap.of([
  {key:'Enter',run:view=>tableKey(view,'Enter') || newParagraph(view)},
  {key:'Mod-Enter',run:view=>tableKey(view,'newRow') || newParagraph(view,true)},
  {key:'Shift-Enter',run:view=>tableKey(view,'break')},
  {key:'Tab',run:view=>tableKey(view,'Tab'),shift:view=>tableKey(view,'BackTab')},
  {key:'Backspace',run:demoteHeading},
]))
