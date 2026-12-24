import { computed, ref, shallowRef } from 'vue'
import { acknowledge, pendingKey, previousReceipt, type WriteObserver } from './receipts.ts'
import { desktopCall } from './api.ts'
import type { KnowledgePoint, PointChange, Link } from '../points'

type Command = PointChange & {requestId:string; library:string; base:number}
type Pending = {command:Command; digest:string}
type Receipt = {requestId:string; id:string; version:number; action:Command['action']}
type Detached = Link & {note:string;from:string}
type Snapshot = {points:KnowledgePoint[]; version:number; redirects:Record<string,string>; detached:Detached[]}

async function checksum(command:Command) {
  const bytes=new TextEncoder().encode(JSON.stringify(command))
  return btoa(String.fromCharCode(...new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))))
}

export function useDesktopPoints(library:string,onWrite?:WriteObserver) {
  const key=pendingKey(library,'points')
  const points=shallowRef<KnowledgePoint[]>([])
  const redirects=shallowRef<Record<string,string>>({})
  const detached=shallowRef<Detached[]>([])
  const byId=computed(()=>new Map(points.value.map(p=>[p.id,p])))
  function resolve(id:string) {
    return byId.value.get(redirects.value[id] ?? id)
  }
  const version=ref(0)
  const busy=ref(false)
  const retry=ref(false)
  const warning=ref('')
  const pending=shallowRef<Pending>()
  let ticket=0

  try {
    const raw=localStorage.getItem(key)
    if (raw!==null) {
      const record=JSON.parse(raw) as Pending
      if (record.command.library!==library || !record.command.requestId) throw new Error()
      pending.value=record
    }
  } catch {
    warning.value='无法读取上次知识点变更，请先核对本机记录。'
  }

  async function refresh() {
    const request=++ticket
    const data=await desktopCall<Snapshot>(library,'points.list')
    if (!Array.isArray(data.points) || !Number.isSafeInteger(data.version)) throw new Error('知识点清单无效')
    // A source edit may change bindings without advancing point_version.
    if (data.version<version.value || (request!==ticket && data.version===version.value)) return
    redirects.value=data.redirects
    detached.value=data.detached
    points.value=data.points
    version.value=data.version
  }

  function finish() {
    localStorage.removeItem(key)
    pending.value=undefined
  }

  async function submit(change?:PointChange,base=version.value) {
    if (busy.value || (change && pending.value) || (!change && !pending.value)) return
    busy.value=true
    warning.value=''
    const resend=retry.value
    let sent=false
    retry.value=false
    try {
      if (change) {
        const command={...change,base,library,requestId:crypto.randomUUID(),...previousReceipt(library,'points')}
        const record={command,digest:await checksum(command)}
        try {
          if (localStorage.getItem(key)!==null) throw new Error()
          localStorage.setItem(key,JSON.stringify(record))
        } catch { throw new Error('未能保留变更记录，未提交。请核对本机存储。') }
        pending.value=record
      }
      const {command,digest}=pending.value!
      let receipt:Receipt|undefined
      if (!change) {
        if (command.library!==library || digest!==await checksum(command)) throw new Error('待核变更已损坏，不能重发。')
        const prior=await desktopCall<Receipt|{found:false}>(library,'points.lookup',command)
        if (!('found' in prior)) receipt=prior
        else if (prior.found!==false) throw new Error('无法核实知识点凭据。')
        else if (!resend) {
          retry.value=true
          return
        }
      }
      if (!receipt) {
        sent=true
        const result=await desktopCall<Receipt|{rejected:string}>(library,'points.change',command)
        if ('rejected' in result) {
          finish()
          await refresh()
          throw new Error(result.rejected)
        }
        receipt=result
      }
      const id=command.action==='merge'?command.target:command.id
      if (receipt.requestId!==command.requestId || receipt.id!==id || receipt.version!==command.base+1 ||
          receipt.action!==command.action) throw new Error('知识点凭据与原操作不一致。')
      await refresh()
      if (version.value<receipt.version) throw new Error('变更已确认，请重新读取云图。')
      finish()
      acknowledge(library,'points',receipt.requestId)
      onWrite?.(library,'confirmed')
      return {id,command}
    } catch(error) {
      if (!pending.value) throw error
      if (sent) onWrite?.(library,'unknown')
      warning.value=error instanceof Error ? error.message : '未核实知识点变更。'
    } finally {
      busy.value=false
    }
  }

  return {points,byId,resolve,detached,version,busy,retry,pending,warning,refresh,submit}
}
