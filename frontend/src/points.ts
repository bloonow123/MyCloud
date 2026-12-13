import { computed, ref, shallowRef } from 'vue'
import { account, authorized } from './access'
import { useCommands } from './commands'

export type Binding = {
  note:string; anchor:string|null; title:string; revision:number
  kind:'page'|'section'|'element'|'range'; start:number; end:number
  state:'ok'|'deleted'|'missing'|'unresolved'
}
type Link = {target:string; context:string}
export type KnowledgePoint = {
  id:string; name:string; aliases:string[]; question:string; lit:boolean
  bindings:Binding[]; references:Link[]
  visits:{firstAt:string; lastAt:string; count:number; seconds:number}|null
}
type Evidence = Pick<Binding,'note'|'anchor'|'revision'> & Partial<Pick<Binding,'kind'|'start'|'end'>>
export type PointChange =
  | Omit<KnowledgePoint,'visits'|'bindings'> & {action:'put'; bindings:Evidence[]}
  | {action:'merge'; id:string; target:string; token:string}

export type MergePreview = {
  version:number; id:string; target:string; token:string
  incoming:number; outgoing:number; aliases:string[]; bindings:number; collapsed:string[]
}

export function matchesPoint(point:KnowledgePoint,query:string) {
  const q = query.trim().toLowerCase()
  return !q || [point.name,point.question,...point.aliases].some(value=>value.toLowerCase().includes(q))
}

export function usePoints() {
  const library = account.value!.library
  const points = shallowRef<KnowledgePoint[]>([])
  const byId = computed(()=>new Map(points.value.map(point=>[point.id,point])))
  const version = ref(0)
  let read = 0
  async function refresh() {
    const ticket = ++read
    const res = await authorized('/api/points')
    const data = await res.json()
    if (!res.ok || data.library!==library || !Array.isArray(data.points) || !Number.isSafeInteger(data.version)) {
      throw new Error(data.error || '无法读取知识点。')
    }
    // A page save can change binding positions without changing point metadata.
    if (data.version<version.value || (ticket!==read && data.version===version.value)) return
    points.value = data.points
    version.value = data.version
  }
  const commands = useCommands<PointChange>('points',version,refresh,
    change=>change.action==='merge' ? change.target : change.id)
  return { points, byId, version, refresh, ...commands }
}

export type PointState = ReturnType<typeof usePoints>
