import { StateEffect, StateField, type EditorState } from '@codemirror/state'
import { BlockType, gutter, GutterMarker, ViewPlugin, type BlockInfo, type EditorView, type ViewUpdate } from '@codemirror/view'
import { ParagraphSpace } from './live'

export type PagePoint = {
  id:string; name:string; hue:number
  range?:{first:number; last:number}
}

export const setPagePoints=StateEffect.define<readonly PagePoint[]>()
export const pagePointState=StateField.define<readonly PagePoint[]>({
  create:()=>[],
  update(value,tr) {
    for (const effect of tr.effects) if (effect.is(setPagePoints)) return effect.value
    return value
  },
})

class LineLabel extends GutterMarker {
  constructor(readonly number:string,readonly title:string,readonly layers:string) { super() }
  eq(other:LineLabel) {
    return this.number===other.number && this.title===other.title && this.layers===other.layers
  }
  toDOM() {
    const span=document.createElement('span')
    span.textContent=this.number
    if (this.title) {
      span.title=this.title
      span.style.backgroundImage=this.layers
    }
    return span
  }
}

// CodeMirror supplies measured visual blocks, including wraps and replacement
// widgets. Never create a marker for every source line of a long document.
function label(state:EditorState, block:BlockInfo, gap=false) {
  const first=state.doc.lineAt(block.from).number
  const last=gap ? first : state.doc.lineAt(block.to).number
  const names=[], layers=[]
  for (const {name,range,hue} of state.field(pagePointState)) {
    if (!range || range.last<first || range.first>last) continue
    names.push(name)
    const ink='hsl('+hue+' 54% 46% / 18%)'
    layers.push('linear-gradient('+ink+','+ink+')')
  }
  if (gap && !names.length) return null
  return new LineLabel(gap?'':String(first),names.join('、'),layers.join(','))
}

const margin=gutter({
  class:'cm-lineNumbers mc-knowledge-margin',
  lineMarker:(view,block)=>label(view.state,block),
  widgetMarker:(view,widget,block)=>label(view.state,block,widget instanceof ParagraphSpace),
  lineMarkerChange:update=>update.startState.field(pagePointState)!==update.state.field(pagePointState),
})

// Only the digits move. The background and the gutter hit area retain
// CodeMirror's full block height, including all soft wraps.
const alignNumbers={
  read(view:EditorView) {
    const rows=new Map<number,BlockInfo>()
    for (const line of view.viewportLineBlocks) {
      // A paragraph gap and the following text can share a visual block.
      for (const block of Array.isArray(line.type) ? line.type : [line]) {
        if (block.type===BlockType.Text && block.height!==view.defaultLineHeight && block.length) {
          rows.set(view.state.doc.lineAt(block.from).number,block)
        }
      }
    }
    const changes=new Map<HTMLElement,string>()
    for (const el of view.dom.querySelectorAll<HTMLElement>('.mc-knowledge-margin span')) {
      const block=rows.get(Number(el.textContent))
      let first=''
      if (block) {
        const start=view.coordsAtPos(block.from,1), end=view.coordsAtPos(block.to,-1)
        // At tight line spacing two glyph boxes can overlap at their edges.
        if (start && end && end.top>(start.top+start.bottom)/2 && start.bottom<(end.top+end.bottom)/2) {
          const center=(start.top+start.bottom)/2
          first=2*(center-view.documentTop-block.top)/view.scaleY+'px'
        }
      }
      if (el.style.gridTemplateRows!==first) changes.set(el,first)
    }
    return changes
  },
  write(changes:Map<HTMLElement,string>) {
    for (const [el,first] of changes) el.style.gridTemplateRows=first
  },
}

export const knowledgeMargin=[margin,ViewPlugin.fromClass(class {
  constructor(view:EditorView) { view.requestMeasure(alignNumbers) }
  update(update:ViewUpdate) {
    if (update.geometryChanged || update.viewportChanged ||
        update.startState.field(pagePointState)!==update.state.field(pagePointState)) {
      update.view.requestMeasure(alignNumbers)
    }
  }
})]
