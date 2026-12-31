import { StateEffect, StateField, type EditorState, type Text } from '@codemirror/state'
import { EditorView, ViewPlugin, type ViewUpdate } from '@codemirror/view'
import { ensureSyntaxTree } from '@codemirror/language'
import { isolateHistory } from '@codemirror/commands'
import type { SyntaxNode, Tree } from '@lezer/common'
import { decodeHTMLStrict } from 'entities/decode'

export type Heading = { text: string; level: number; line: number }
export type LocalPoint = { name: string; line: number; endLine: number; hue: number }
type DefinitionMap = ReadonlyMap<string,string>
type Slice = (from:number,to:number) => string

// CommonMark destinations are not necessarily the literal bytes in the file.
// URI escapes stay intact until the file and fragment have been separated.
function destination(raw:string) {
  if (raw.startsWith('<') && raw.endsWith('>')) raw=raw.slice(1,-1)
  return raw.replace(/\\[!-/:-@\[-`{-~]|&(?:#[xX][a-f0-9A-F]+|#\d+|[a-zA-Z0-9]+);/g,
    value=>value[0]==='\\' ? value.slice(1) : decodeHTMLStrict(value))
}

function label(text:string) { return text.slice(1,-1).trim().replace(/\s+/g,' ').toLowerCase() }

function reference(node:SyntaxNode, slice:Slice) {
  const [a,b,paren]=node.getChildren('LinkMark')
  if (!a || !b || paren) return
  const ref=node.getChild('LinkLabel')
  const id=label(ref && ref.to>ref.from+2 ? slice(ref.from,ref.to) : slice(a.to-1,b.to))
  return {id,from:b.to,to:node.to}
}

export function linkURL(node:SyntaxNode, slice:Slice, definitions:DefinitionMap) {
  const url=node.getChild('URL')
  if (url) return destination(slice(url.from,url.to))
  const ref=reference(node,slice)
  if (ref) return definitions.get(ref.id)
}

const invalidName=/["<>\u0000-\u001f\u007f]/u
export function pointMarker(doc:Text, kind:string, from:number) {
  if (kind!=='HTMLTag' && kind!=='CommentBlock') return
  const row=doc.lineAt(from)
  if (from!==row.from+row.text.length-row.text.trimStart().length || from-row.from>3) return
  if (kind==='CommentBlock' && row.text.trim()==='<!-- /mycloud -->') return {row,name:''}
  const name=/^<a name="mycloud:([^"]+)"><\/a>$/.exec(row.text.trim())?.[1].trim()
  if (kind==='HTMLTag' && name && !invalidName.test(name)) return {row,name}
}

// This is the live outline, not the saved graph or the authority for file edits.
function inspect(doc:Text, tree:Tree) {
  const headings:Heading[]=[], pairs:LocalPoint[]=[], stack:LocalPoint[]=[]
  const names=new Set<string>(), duplicates=new Set<string>()
  const protectedBlocks:{from:number;to:number;open:boolean}[]=[]
  const definitions=new Map<string,string>()
  const rawDefinitions=new Map<string,string|null>()
  let broken=false
  tree.iterate({
    enter(ref) {
      const {name,from,to}=ref
      const marker=pointMarker(doc,name,from)
      if (marker) {
        if (marker.name) {
          if (names.has(marker.name)) duplicates.add(marker.name)
          names.add(marker.name)
          const point={name:marker.name,line:marker.row.number,endLine:0,hue:(145+pairs.length*137)%360}
          stack.push(point)
          pairs.push(point)
        } else {
          const point=stack.pop()
          if (point) point.endLine=marker.row.number
          else broken=true
        }
        return false
      }
      if (name==='LinkReference') {
        const key=ref.node.getChild('LinkLabel'), url=ref.node.getChild('URL')
        if (key && url) {
          const id=label(doc.sliceString(key.from,key.to))
          const raw=doc.sliceString(url.from,url.to), title=ref.node.getChild('LinkTitle')
          // Keep spelling, escaping and titles for paste. Preview follows the first
          // definition, but a duplicate isn't safe to turn into a permanent edit.
          rawDefinitions.set(id,definitions.has(id) ? null : raw+(title?' '+doc.sliceString(title.from,title.to):''))
          if (!definitions.has(id)) definitions.set(id,destination(raw))
        }
        return false
      }
      if (name.startsWith('ATXHeading') || name.startsWith('SetextHeading')) {
        const text=doc.sliceString(from,to)
        const title=name.startsWith('ATX')
          ? text.replace(/^#{1,6}(?:\s+|$)/,'').replace(/\s+#+\s*$/,'').trim()
          : text.slice(0,text.lastIndexOf('\n')).trim()
        if (title) headings.push({text:title,line:doc.lineAt(from).number,level:Number(name.at(-1))})
        return false
      }
      if (['FencedCode','CodeBlock','Table','DisplayMath','UnclosedMath','CommentBlock','HTMLBlock'].includes(name)) {
        const close=ref.node.lastChild
        const open=name==='UnclosedMath'||(name==='FencedCode' && (close?.name!=='CodeMark'||close.from===from))
        protectedBlocks.push({from,to,open})
        return false
      }
    },
  })
  return {
    headings,points:pairs.filter(p=>p.endLine && !duplicates.has(p.name)),
    names,definitions:definitions.size ? definitions : empty.definitions,rawDefinitions,
    protectedBlocks,broken:broken||!!stack.length,
  }
}

const publish=StateEffect.define<ReturnType<typeof inspect>>()
const empty={points:[] as LocalPoint[],definitions:new Map<string,string>()}
type Structure=Pick<ReturnType<typeof inspect>,'points'|'definitions'> & {rawDefinitions?:ReadonlyMap<string,string|null>}
export const structureState=StateField.define<Structure>({
  create:()=>empty,
  update(previous,tr) {
    for (const effect of tr.effects) if (effect.is(publish)) return effect.value
    if (!tr.docChanged) return previous
    // Keep line colors stable while typing, but never resolve an address from
    // an out-of-date reference definition during the next parse slice.
    if (tr.startState.doc.lines!==tr.newDoc.lines) return empty
    return previous.rawDefinitions ? {points:previous.points,definitions:empty.definitions} : previous
  },
})

type ReferenceRange={id:string;from:number;to:number;definition:boolean;inline?:string}

// Only edit the label after the alias (or the zero-width position after a
// shortcut). An image inside a link can therefore keep both original aliases.
function referenceRanges(doc:Text, tree:Tree, from=0, to=doc.length) {
  const ranges:ReferenceRange[]=[]
  const slice=(a:number,b:number)=>doc.sliceString(a,b)
  let partial=false
  tree.iterate({from,to,enter(part) {
    if (part.to<=from || part.from>=to) return false
    const {name}=part
    if (name!=='LinkReference' && name!=='Link' && name!=='Image') return
    const {node}=part
    if (name==='LinkReference') {
      const key=node.getChild('LinkLabel')
      if (!key || node.from<from || node.to>to) partial=true
      else ranges.push({id:label(slice(key.from,key.to)),from:key.from-from,to:key.to-from,definition:true})
      return false
    }
    const ref=reference(node,slice)
    if (!ref) return
    if (node.from<from || node.to>to) {
      if (ref.from<to && ref.to>from) partial=true
      return
    }
    ranges.push({id:ref.id,from:ref.from-from,to:ref.to-from,definition:false})
  }})
  return partial ? null : ranges
}

export function copyReferences(state:EditorState, tree:Tree) {
  const {from,to}=state.selection.main
  const ranges=referenceRanges(state.doc,tree,from,to)
  if (!ranges?.length) return ranges
  // Copy can immediately follow an edit, before the debounced outline update.
  let definitions=state.field(structureState).rawDefinitions
  if (!definitions) {
    const complete=ensureSyntaxTree(state,state.doc.length,8)
    if (!complete) return null
    definitions=inspect(state.doc,complete).rawDefinitions
  }
  const included=new Set(ranges.filter(r=>r.definition).map(r=>r.id))
  for (const range of ranges) {
    const body=definitions.get(range.id)
    if (body===null) return null
    if (included.has(range.id)) continue
    if (body===undefined) {
      if (range.to!==range.from) return null
      continue // An unmatched shortcut can just be ordinary text such as [0,1].
    }
    range.inline='('+body+')'
  }
  return ranges.sort((a,b)=>a.from-b.from)
}

export function pasteReferences(state:EditorState, text:string, ranges:ReferenceRange[]) {
  // When both the reference and definition were selected, let the ordinary
  // file rewriter move the definition. Rename only colliding labels, so a
  // pasted definition cannot silently bind an existing target reference.
  const renamed=new Map<string,string>()
  if (ranges.some(r=>r.definition)) {
    const tree=ensureSyntaxTree(state,state.doc.length,8)
    const target=tree && referenceRanges(state.doc,tree)
    if (!target) return
    const {from,to}=state.selection.main
    const occupied=new Set(target.filter(r=>from===to || r.from<from || r.to>to).map(r=>r.id))
    const used=new Set([...occupied,...ranges.map(r=>r.id)])
    for (const {id,definition} of ranges) {
      if (!definition || !occupied.has(id)) continue
      let n=2
      while (used.has(id+'-'+n)) n++
      const fresh=id+'-'+n
      used.add(fresh)
      renamed.set(id,'['+fresh+']')
    }
  }
  let result='', cursor=0
  for (const {id,from,to,inline} of ranges) {
    const replacement=inline ?? renamed.get(id)
    if (!replacement) continue
    result+=text.slice(cursor,from)+replacement
    cursor=to
  }
  return result+text.slice(cursor)
}

export function outlineUpdates(changed:(headings:Heading[],points:LocalPoint[])=>void) {
  // A long document may extend past CM's initial viewport parse. Advance it
  // in bounded slices between keystrokes, never in the input transaction.
  return ViewPlugin.fromClass(class {
    timer=0
    constructor(view:EditorView) { this.schedule(view,0) }
    update(update:ViewUpdate) {
      if (update.docChanged) this.schedule(update.view,update.state.doc.lines<1000?30:150)
    }
    schedule(view:EditorView,delay:number) {
      window.clearTimeout(this.timer)
      this.timer=window.setTimeout(()=>{
        const {state}=view
        const tree=ensureSyntaxTree(state,state.doc.length,8)
        if (!tree) return this.schedule(view,16)
        const result=inspect(state.doc,tree)
        view.dispatch({effects:publish.of(result)})
        changed(result.headings,result.points)
      },delay)
    }
    destroy() { window.clearTimeout(this.timer) }
  })
}

export function collectPoint(view:EditorView, name:string, warn:(s:string)=>void) {
  const {state}=view
  const {doc,selection}=state
  const fail=(message:string)=>{ warn(message); return false }
  if (state.readOnly) return fail('请先切换到编辑模式。')
  if (view.compositionStarted || selection.ranges.length!==1) return fail('请先选定一段连续的原文。')
  name=name.trim()
  if (!name || invalidName.test(name)) return fail('请输入知识点名称，不要使用双引号、尖括号或控制字符。')
  const tree=ensureSyntaxTree(state,doc.length,25)
  if (!tree) return fail('正文仍在解析，请稍后再试。')
  const {points,names,broken,protectedBlocks}=inspect(doc,tree)
  if (names.has(name)) return fail('本篇文章已有同名知识点。')
  if (broken) return fail('本篇有未配对的知识点标记，请先核对源码。')
  const selected=selection.main
  const first=doc.lineAt(selected.empty?0:selected.from)
  const last=doc.lineAt(selected.empty?doc.length:selected.to-1)
  const from=first.from, to=last.to
  if (!doc.sliceString(from,to).trim()) return fail('请先输入或选择一段正文。')
  if (points.some(p=>(first.number<=p.line && p.line<=last.number)!==(first.number<=p.endLine && p.endLine<=last.number))) {
    return fail('知识点可以完整嵌套，不能只选中另一知识点的一侧边界。')
  }
  if (protectedBlocks.some(b=>b.from<to && b.to>from && (b.open || b.from<from || b.to>to))) {
    return fail('请选择完整的代码块、公式或表格，并核对结束标记。')
  }
  const start=(from && doc.line(first.number-1).text.trim()?'\n':'')+'<a name="mycloud:'+name+'"></a>\n\n'
  const end='\n\n<!-- /mycloud -->'+(to<doc.length && doc.line(last.number+1).text.trim()?'\n':'')
  view.dispatch({
    changes:[{from,insert:start},{from:to,insert:end}],
    selection:{anchor:from+start.length,head:to+start.length},
    annotations:isolateHistory.of('full'),scrollIntoView:true,userEvent:'input.point',
  })
  view.focus()
  return true
}
