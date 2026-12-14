import { computed, ref, shallowRef, watch } from 'vue'
import { knowledgeLibrary, matchesPoint, readKnowledge, type PointState } from './points'

type Hit = {id:string; title:string; line:number; revision:number; snippet:string}

export function useMapSearch(model:PointState, visible:()=>boolean) {
  const query=ref('')
  const limit=ref(80)
  const hits=shallowRef<Hit[]>([])
  const status=ref('')
  const term=computed(()=>query.value.trim())
  const local=computed(()=>term.value
    ? new Set(model.points.value.filter(p=>matchesPoint(p,term.value)).map(p=>p.id)) : null)
  // Only attribute a text match to a point when both the revision and
  // line fall inside one of its verified sources. Other pages stay readable.
  const matches=computed(()=>{
    if (!local.value || !hits.value.length) return local.value
    const ids=new Set(local.value)
    for (const point of model.points.value) {
      if (point.bindings.some(b=>b.state==='ok' && hits.value.some(hit=>
        hit.id===b.note && hit.revision===b.revision && hit.line>b.start && hit.line<=b.end))) ids.add(point.id)
    }
    return ids
  })
  const shown=computed(()=>matches.value
    ? model.points.value.filter(p=>matches.value!.has(p.id)) : model.points.value)

  watch([term,visible,knowledgeLibrary,model.points],([q,active,library],_,cleanup)=>{
    hits.value=[]
    limit.value=80
    status.value=''
    if (!q || !active || !library) return
    const controller=new AbortController()
    const {signal}=controller
    const timer=window.setTimeout(async()=>{
      try {
        const data=await readKnowledge<{results:Hit[];partial:boolean;next?:number}>(
          'search',{q,limit:20},'/api/search?'+new URLSearchParams({q,limit:'20'}),
          AbortSignal.any([signal,AbortSignal.timeout(12000)]))
        if (signal.aborted) return
        if (!Array.isArray(data.results)) throw new Error()
        hits.value=data.results
        status.value=data.partial ? '正文索引不完整' : data.next!=null ? '仅显示前 20 条笔记结果' : ''
      } catch {
        if (!signal.aborted) status.value='暂时只能查知识点'
      }
    },150)
    cleanup(()=>{controller.abort();window.clearTimeout(timer)})
  })
  return {query,limit,hits,status,matches,local,shown}
}
