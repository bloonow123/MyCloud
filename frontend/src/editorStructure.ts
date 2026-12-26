import { EditorState, StateEffect, StateField, type Text } from '@codemirror/state'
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

export function linkURL(node:SyntaxNode, slice:Slice, definitions:DefinitionMap) {
  const url=node.getChild('URL')
  if (url) return destination(slice(url.from,url.to))
  const ref=node.getChild('LinkLabel')
  if (ref && ref.to>ref.from+2) return definitions.get(label(slice(ref.from,ref.to)))
  const [a,b]=node.getChildren('LinkMark')
  if (a && b) return definitions.get(label(slice(a.to-1,b.to)))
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
          if (!definitions.has(id)) definitions.set(id,destination(doc.sliceString(url.from,url.to)))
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
    names,definitions:definitions.size ? definitions : empty.definitions,
    protectedBlocks,broken:broken||!!stack.length,
  }
}

const publish=StateEffect.define<ReturnType<typeof inspect>>()
const empty={points:[] as LocalPoint[],definitions:new Map<string,string>()}
export const structureState=StateField.define<Pick<ReturnType<typeof inspect>,'points'|'definitions'>>({
  create:()=>empty,
  update(previous,tr) {
    for (const effect of tr.effects) if (effect.is(publish)) return effect.value
    if (!tr.docChanged) return previous
    // Keep line colors stable while typing, but never resolve an address from
    // an out-of-date reference definition during the next parse slice.
    if (tr.startState.doc.lines!==tr.newDoc.lines) return empty
    return previous.definitions.size ? {points:previous.points,definitions:empty.definitions} : previous
  },
})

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
