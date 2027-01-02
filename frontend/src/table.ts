import {EditorState, type ChangeSpec, type Line, type Range} from '@codemirror/state'
import {BlockWrapper, Decoration, WidgetType, type EditorView} from '@codemirror/view'
import {syntaxTree} from '@codemirror/language'
import type {SyntaxNode} from '@lezer/common'

// Lezer skips empty cells. Keep them in the same offset map for rendering,
// clicks and keys. A separator is escaped only after an odd number of slashes.
export function tableCells(line:string){
  const values:ReturnType<typeof add>[]=[]
  const first=line.length-line.trimStart().length
  let start=line[first]==='|'?first+1:0
  function add(end:number){
    const raw=line.slice(start,end),text=raw.trim()
    const from=start+(text?raw.length-raw.trimStart().length:Math.floor(raw.length/2))
    // Hide at most one space of Markdown padding on each side. Additional
    // spaces are editable, especially the one just typed before the next word.
    const left=start===0?0:Math.min(from,start+1)
    const right=end===line.length?end:Math.max(from+text.length,end-1)
    return {from,end,text,left,right}
  }
  for(let i=start;i<line.length;i++){
    if(line[i]==='\\'){i++;continue}
    if(line[i]!=='|')continue
    values.push(add(i))
    start=i+1
  }
  if(!values.length||line.slice(start).trim())values.push(add(line.length))
  return values
}

export function rowBlock(state:EditorState,line:Line){
  const tree=syntaxTree(state)
  if(line.to>tree.length)return
  let node=tree.resolve(line.from+line.text.trimEnd().length,-1)
  while(node.parent&&node.parent.name!=='Document')node=node.parent
  return node
}

function currentCell(state:EditorState){
  const {doc,selection}=state
  const {head}=selection.main
  const line=doc.lineAt(head),node=rowBlock(state,line)
  if(node?.name!=='Table')return
  const cells=tableCells(line.text)
  const index=cells.findIndex(c=>head<=line.from+c.end)
  const column=index<0?cells.length-1:index
  return {node,line,cells,column,cell:cells[column]}
}

// A single-cell edit must not accidentally create another column or a
// paragraph. Keep Markdown escapes intact and leave structural commands,
// multi-cell selections, undo and source-mode edits alone.
export const cellInput=EditorState.transactionFilter.of(tr=>{
  const state=tr.startState
  if(!tr.docChanged||state.readOnly||state.selection.ranges.length!==1||
    !(tr.isUserEvent('input.type')||tr.isUserEvent('input.paste')))return tr
  const here=currentCell(state)
  if(!here)return tr
  const {line,cell}=here
  const changes:ChangeSpec[]=[]
  tr.changes.iterChanges((from,to,start,_end,inserted)=>{
    if(from<line.from+cell.left||to>line.from+cell.right)return
    const text=inserted.toString()
    if(!/[|\n]/.test(text))return
    let escape=false
    for(let i=from-line.from-1;line.text[i]==='\\';i--)escape=!escape
    for(let i=0;i<text.length;i++){
      const c=text[i]
      if(c==='\n'||c==='|'&&!escape){
        changes.push({from:start+i,to:start+i+1,insert:c==='\n'?'<br />':'\\|'})
      }
      escape=c==='\\'&&!escape
    }
  })
  return changes.length?[tr,{changes,sequential:true}]:tr
})

export function tableCursor(state:EditorState){
  const here=currentCell(state)
  if(!here)return
  const {node,line,cell,column}=here
  const {doc}=state
  if(line.number===doc.lineAt(node.from).number+1){
    const row=doc.line(line.number+(line.to<node.to?1:-1))
    const values=tableCells(row.text)
    return {anchor:row.from+values[Math.min(column,values.length-1)].from}
  }
  const head=state.selection.main.head
  const anchor=Math.max(line.from+cell.left,Math.min(head,line.from+cell.right))
  if(anchor!==head)return {anchor}
}

// The hidden pipes and alignment row are structural, not deletable spaces.
export function tableEdge(view:EditorView,forward:boolean,remove=false){
  const {state}=view
  const {selection,doc}=state
  if(state.readOnly||view.compositionStarted||!selection.main.empty||selection.ranges.length!==1)return false
  const here=currentCell(state)
  if(!here)return false
  const {node,line,cell,column,cells}=here
  const pos=selection.main.head-line.from
  if(forward?pos<cell.right:pos>cell.left)return false
  if(remove)return true
  const next=cells[column+(forward?1:-1)]
  let target=line
  if(!next){
    const first=doc.lineAt(node.from).number,last=doc.lineAt(node.to).number
    let n=line.number+(forward?1:-1)
    if(n===first+1)n+=forward?1:-1
    if(n<first||n>last){
      const anchor=forward?Math.min(doc.length,node.to+1):Math.max(0,node.from-1)
      view.dispatch({selection:{anchor},scrollIntoView:true})
      return true
    }
    target=doc.line(n)
  }
  const value=next??tableCells(target.text).at(forward?0:-1)!
  view.dispatch({selection:{anchor:target.from+(forward?value.left:value.right)},scrollIntoView:true})
  return true
}

export function tableAlignment(divider:string){
  return tableCells(divider).map(({text})=>
    text.endsWith(':') ? (text.startsWith(':')?'center':'right') : text.startsWith(':')?'left':'')
}

const wrapper=BlockWrapper.create({tagName:'div',attributes:{class:'mc-table mc-grid',role:'table'}})
const row=Decoration.line({class:'mc-table-row',attributes:{role:'row'}})
const divider=Decoration.line({class:'mc-table-divider',attributes:{'aria-hidden':'true'}})
const edge=Decoration.replace({})

class CellBreak extends WidgetType {
  toDOM(){return document.createElement('br')}
}
export const cellBreak=Decoration.replace({widget:new CellBreak()})

// A row remains a real CodeMirror line. Each outer mark encloses the original
// text (even an empty cell's pipe), inside which normal inline decorations,
// selections, composition and history work without a second editor.
export function editableTable(state:EditorState,node:SyntaxNode,span:{from:number;to:number},
  ranges:Range<Decoration>[],cells:Range<Decoration>[],tables:Range<BlockWrapper>[]){
  const {doc}=state
  const first=doc.lineAt(node.from),last=doc.lineAt(node.to)
  const align=tableAlignment(doc.line(first.number+1).text)
  tables.push(wrapper.range(first.from,last.to))
  const end=Math.min(last.number,doc.lineAt(span.to).number)
  for(let i=Math.max(first.number,doc.lineAt(span.from).number);i<=end;i++){
    const line=doc.line(i)
    if(i===first.number+1){
      ranges.push(divider.range(line.from))
      continue
    }
    ranges.push(row.range(line.from))
    const values=tableCells(line.text)
    let start=0
    for(const [index,value] of values.entries()){
      const stop=index===values.length-1?line.length:value.end
      if(start===stop)continue
      const from=line.from+value.left,to=line.from+value.right
      const {head}=state.selection.main
      const active=head>=from && head<=to
      const cell=Decoration.mark({
        inclusive:true,
        tagName:i===first.number?'th':'td',
        class:active?'mc-cell mc-cell-active':'mc-cell',
        attributes:{style:align[index]?'text-align:'+align[index]:'','data-col':String(index)},
      })
      cells.push(cell.range(line.from+start,line.from+stop))
      if(from>line.from+start)ranges.push(edge.range(line.from+start,from))
      if(to<line.from+stop)ranges.push(edge.range(to,line.from+stop))
      start=stop
    }
  }
}
