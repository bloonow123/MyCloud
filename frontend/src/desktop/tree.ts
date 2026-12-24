import { invoke } from '@tauri-apps/api/core'
import { computed, ref, shallowRef } from 'vue'
import { acknowledge, pendingKey, previousReceipt, type WriteObserver } from './receipts.ts'
import type { Change, Page } from '../tree'

type Snapshot = { library:string; treeVersion:number; notes:Page[] }
type Command = Change & { library:string; requestId:string; base:number }
type Pending = { command:Command; digest:string }
type Receipt = Pick<Command,'library'|'requestId'|'action'> & { id:string; treeVersion:number }

async function checksum(request:Command) {
  const bytes=new TextEncoder().encode(JSON.stringify(request))
  const hash=await crypto.subtle.digest('SHA-256',bytes)
  return btoa(String.fromCharCode(...new Uint8Array(hash)))
}

function reason(error:unknown) {
  return error && typeof error==='object' && 'message' in error ? String(error.message) : String(error)
}

export function useDesktopTree(beforePurgeRetry:(library:string,id:string)=>Promise<void>,onWrite?:WriteObserver) {
  const notes=shallowRef<Page[]>([])
  const byId=computed(()=>new Map(notes.value.map(page=>[page.id,page])))
  const version=ref(0)
  const busy=ref(false)
  const pending=shallowRef<Pending>()
  const retry=ref(false)
  const warning=ref('')
  let library=''
  let key=''

  function path(id:string|null) {
    const result:Page[]=[]
    for (let page=id && byId.value.get(id);page;page=page.parent && byId.value.get(page.parent)) {
      result.push(page)
    }
    return result.reverse()
  }

  async function attach(snapshot:Snapshot) {
    if (busy.value) throw new Error('请等待页面树操作完成')
    library=snapshot.library
    key=pendingKey(library,'tree')
    notes.value=snapshot.notes
    version.value=snapshot.treeVersion
    pending.value=undefined
    retry.value=false
    warning.value=''
    try {
      const saved=localStorage.getItem(key)
      if (saved===null) return
      const record=JSON.parse(saved) as Pending
      if (record.command.library!==library || !record.command.requestId) throw new Error()
      pending.value=record
    } catch {
      warning.value='无法读取上次操作记录，请先核对页面树。'
      return
    }
    // Recovery only checks the original request. It never repeats the write
    // or asks the editor to insert a link at an unknown cursor position.
    await submit()
  }

  async function read(minimum=version.value) {
    const data=await invoke<Snapshot>('read_tree',{library})
    if (data.library!==library || !Number.isSafeInteger(data.treeVersion)
        || data.treeVersion<minimum || !Array.isArray(data.notes)) throw new Error('未能核实最新页面树')
    notes.value=data.notes
    version.value=data.treeVersion
  }

  async function refresh() {
    if (busy.value || pending.value) return
    busy.value=true
    warning.value=''
    try { await read() }
    catch (error) { warning.value=reason(error) }
    finally { busy.value=false }
  }

  function finish() {
    localStorage.removeItem(key)
    pending.value=undefined
  }

  async function submit(change?:Change,base=version.value) {
    if (busy.value || (change && pending.value) || (!change && !pending.value)) return
    const resend=retry.value
    let sent=false
    busy.value=true
    retry.value=false
    warning.value=''
    try {
      if (change) {
        const command={...change,library,base,requestId:crypto.randomUUID(),...previousReceipt(library,'tree')}
        const record={command,digest:await checksum(command)}
        // One writer, one outstanding tree operation per library. Losing
        // this key could turn a lost response into a second created page.
        try {
          if (localStorage.getItem(key)!==null) throw new Error()
          localStorage.setItem(key,JSON.stringify(record))
        } catch {
          throw new Error('无法保留新的操作记录，请检查本机存储并核对上次变更。')
        }
        pending.value=record
      }
      const {command:request,digest}=pending.value!
      if (request.library!==library || (!change && digest!==await checksum(request))) {
        throw new Error('待核操作记录已损坏，不能重发。')
      }

      let receipt:Receipt|null=null
      if (!change) {
        receipt=await invoke<Receipt|null>('lookup_tree',{request})
        if (receipt===null && !resend) {
          retry.value=true
          warning.value='未查到凭据，重试仅会发送原操作。'
          return
        }
        // A new draft may exist since the original confirmation. Never let
        // this check obscure a receipt for an already accepted deletion.
        if (receipt===null && request.action==='purge') await beforePurgeRetry(library,request.id)
      }
      if (receipt===null) {
        try {
          sent=true
          receipt=await invoke<Receipt>('change_tree',{request})
        } catch (error) {
          // A failed lookup cannot reject the earlier write.
          if (error && typeof error==='object' && 'kind' in error && error.kind==='rejected') {
            finish()
            await read()
          }
          throw error
        }
      }
      if (receipt.library!==library || receipt.action!==request.action || receipt.requestId!==request.requestId
          || receipt.treeVersion!==request.base+1 || !receipt.id
          || (request.action!=='create' && request.action!=='extract' && receipt.id!==request.id)
          || (request.action==='extract' && receipt.id===request.id)) throw new Error('页面树凭据与原操作不一致')
      await read(Math.max(receipt.treeVersion,version.value))
      // A late receipt can predate a later removal or restore.
      if (version.value===receipt.treeVersion && byId.value.has(receipt.id)===(request.action==='delete' || request.action==='purge')) {
        throw new Error('页面树与已确认的操作不一致')
      }
      finish()
      acknowledge(library,'tree',receipt.requestId)
      onWrite?.(library,'confirmed')
      return {command:request,id:receipt.id}
    } catch (error) {
      if (sent && pending.value) onWrite?.(library,'unknown')
      if (change && !pending.value) throw new Error(reason(error))
      warning.value=reason(error)
    } finally {
      busy.value=false
    }
  }

  async function reorder(id:string,direction:-1|1) {
    const page=byId.value.get(id)
    if (!page) return
    const {parent}=page
    const siblings=notes.value.filter(n=>n.parent===parent)
    const index=siblings.findIndex(n=>n.id===id)
    if (!siblings[index+direction]) return
    const before=siblings[direction<0 ? index-1 : index+2]?.id ?? null
    try { await submit({action:'move',id,parent,before}) }
    catch (error) { warning.value=reason(error) }
  }

  async function move(id:string,parent:string|null,before:string|null) {
    if (!byId.value.has(id) || busy.value || pending.value) return
    try { await submit({action:'move',id,parent,before}) }
    catch (error) { warning.value=reason(error) }
  }

  return { notes,byId,path,version,busy,pending,retry,warning,attach,refresh,submit,reorder,move }
}
