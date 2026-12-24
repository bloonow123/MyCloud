export type Binding = {
  note:string; anchor:string|null; title:string; revision:number
  kind:'page'|'range'; start:number; end:number
  state:'ok'|'deleted'|'missing'|'unresolved'
}
export type Link = {target:string; line:number; embed:boolean}

export function bindingLabel(item:Binding) {
  return item.title+' · '+(item.anchor ? '第 '+(item.start+1)+'–'+item.end+' 行' : '整页')
}
export type KnowledgePoint = {
  id:string; name:string; description:string
  binding:Binding|null; references:Link[]
  visits:{firstAt:string; lastAt:string; count:number; seconds:number}|null
}
export type PointDraft = Pick<KnowledgePoint,'id'|'name'|'description'|'binding'>
type Detaching = {note:string; revision:number; lines:number[]}
export type PointChange =
  | Omit<PointDraft,'binding'> & {action:'put'; binding:Omit<Binding,'title'|'state'>|null; detaching?:Detaching}
  | {action:'merge'; id:string; target:string; token:string}

export function putPoint({id,name,description,binding}:PointDraft,detaching?:Detaching):PointChange {
  const evidence=binding && {note:binding.note,anchor:binding.anchor,revision:binding.revision,
    kind:binding.kind,start:binding.start,end:binding.end}
  return {action:'put',id,name:name.trim(),description:description.trim(),binding:evidence,detaching}
}

export type MergePreview = {
  version:number; id:string; target:string; token:string; binding:Binding|null
  incoming:number; outgoing:number; description:string; droppedBinding:boolean
}

export function isLit(point:KnowledgePoint) {
  return point.binding?.state==='ok'
}

export function matchesPoint(point:KnowledgePoint,query:string) {
  const q=query.trim().toLowerCase()
  return !q || [point.name,point.description].some(value=>value.toLowerCase().includes(q))
}

export type PointState = ReturnType<typeof import('./desktop/points').useDesktopPoints>
