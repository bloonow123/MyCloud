export type Binding = {
  note:string; anchor:string|null; title:string; revision:number
  kind:'page'|'section'|'element'|'range'; start:number; end:number
  state:'ok'|'deleted'|'missing'|'unresolved'
}
export type EvidenceKey = Pick<Binding,'note'|'anchor'>
export type Link = {target:string; context:string; evidence?:EvidenceKey|null}

export function sameSource(item:EvidenceKey,key?:EvidenceKey|null) {
  return item.note===key?.note && item.anchor===key.anchor
}

export function bindingLabel(item:Binding) {
  return item.title+' · '+(item.anchor ? '第 '+(item.start+1)+'–'+item.end+' 行' : '整页')
}
export type KnowledgePoint = {
  id:string; name:string; aliases:string[]; question:string; lit:boolean; home?:string|null
  bindings:Binding[]; references:Link[]
  visits:{firstAt:string; lastAt:string; count:number; seconds:number}|null
}
type Evidence = Pick<Binding,'note'|'anchor'|'revision'> & Partial<Pick<Binding,'kind'|'start'|'end'>>
export type PointChange =
  | Omit<KnowledgePoint,'visits'|'bindings'> & {action:'put'; bindings:Evidence[]}
  | {action:'merge'; id:string; target:string; token:string}

export type MergePreview = {
  version:number; id:string; target:string; token:string; home:string|null
  incoming:number; outgoing:number; aliases:string[]; bindings:number; collapsed:string[]
}

export function matchesPoint(point:KnowledgePoint,query:string) {
  const q = query.trim().toLowerCase()
  return !q || [point.name,point.question,...point.aliases].some(value=>value.toLowerCase().includes(q))
}

export type PointState = ReturnType<typeof import('./desktop/points').useDesktopPoints>
