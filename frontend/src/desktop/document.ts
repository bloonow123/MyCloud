import { invoke } from '@tauri-apps/api/core'
import { shallowReactive, shallowRef } from 'vue'
import { ChangeSet, Text } from '@codemirror/state'
import { editsOf, loadChanges, shifted, type Edit } from '../edits.ts'
import { acknowledge, previousReceipt } from './receipts.ts'
import type { Binding } from '../points'
import type { Asset, Backlink } from '../session'

export type PageId = string
type Note = { id: PageId; revision: number; text: string; assets: Asset[] }
type Submission = { library:string; id:PageId; requestId:string; base:number; text:string; assets:Asset[]; edits?:Edit[]; confirmation?:string }
type Pending = { request:Submission; digest:string }
type Receipt = { library:string; id:PageId; requestId:string; revision:number }
type NotAccepted = Pick<Submission,'library'|'id'|'requestId'|'base'> & {notAccepted:string}
type Draft = Note & { pending?: Pending; changes?:unknown; tail?:unknown }
type Impact = {token:string;items:Backlink[]}

// A desktop window is the exclusive writer of its library. Page IDs alone
// are not unique: two independent libraries can both contain "scratch".
let database: Promise<IDBDatabase> | undefined
function openDrafts() {
  if (database) return database
  const opening=new Promise<IDBDatabase>((resolve,reject)=>{
    const open=indexedDB.open('mycloud-desktop',1)
    open.onupgradeneeded=()=>open.result.createObjectStore('drafts')
    open.onsuccess=()=>{
      const db=open.result
      // A blocked open can still succeed after callers have given up.
      if (database!==opening) return db.close()
      db.onclose=reset
      db.onversionchange=()=>{reset();db.close()}
      resolve(db)
    }
    open.onblocked=()=>reject(new Error('本机草稿库被占用'))
    open.onerror=()=>reject(open.error)
  })
  function reset() {
    if (database===opening) database=undefined
  }
  database=opening
  opening.catch(reset)
  return opening
}

// Receiving a remote tree may hide a locally drafted page. Check closed tabs
// as well, without loading large unsaved image buffers into the renderer.
export async function firstDraft(library:string,id?:PageId) {
  const db=await openDrafts()
  return new Promise<PageId|undefined>((resolve,reject)=>{
    const tx=db.transaction('drafts','readonly')
    const range=id===undefined ? IDBKeyRange.bound([library],[library,[]]) : IDBKeyRange.only([library,id])
    const request=tx.objectStore('drafts').getKey(range)
    tx.oncomplete=()=>resolve((request.result as [string,PageId]|undefined)?.[1])
    tx.onabort=()=>reject(tx.error)
  })
}

// A pasted Markdown image can preview from disk without a copy in the draft.
// Check keys only, including closed tabs; read the live buffers after the await.
export async function checkPurgeDrafts(library:string,id:PageId,orphanAssets:number,
    buffers:()=>ReadonlySet<PageId>,title:(id:PageId)=>string|undefined) {
  let draft:PageId|undefined
  try {
    draft=await firstDraft(library,orphanAssets===0 ? id : undefined)
  } catch {
    throw new Error('无法核实本机草稿，请先检查本地存储后再彻底删除。')
  }
  const open=buffers()
  if (draft===id || open.has(id)) {
    throw new Error('此页仍有本机草稿，请先恢复该页并处理草稿后再彻底删除。')
  }
  const other=draft ?? open.values().next().value
  if (orphanAssets!==0 && other) {
    const label=title(other)
    throw new Error(`${label ? '「'+label+'」' : '其他页面'}仍有本机草稿或待核操作，可能使用待清理的图片。请先保存或处理后再彻底删除。`)
  }
}

async function draft(library:string, id:PageId, value?:Draft|null) {
  const db=await openDrafts()
  return new Promise<Draft|undefined>((resolve,reject)=>{
    const tx=db.transaction('drafts',value===undefined ? 'readonly' : 'readwrite')
    const store=tx.objectStore('drafts')
    const key=[library,id]
    const read=value===undefined ? store.get(key) : undefined
    if (value===null) store.delete(key)
    else if (value) store.put(value,key)
    tx.oncomplete=()=>resolve(read?.result)
    tx.onabort=()=>reject(tx.error)
  })
}

async function digest(request:Submission) {
  const bytes=new TextEncoder().encode(JSON.stringify(request))
  const hash=await crypto.subtle.digest('SHA-256',bytes)
  return btoa(String.fromCharCode(...new Uint8Array(hash)))
}

function checkReceipt(receipt:Receipt, request:Submission) {
  if (receipt.library!==request.library || receipt.id!==request.id || receipt.requestId!==request.requestId
      || receipt.revision!==request.base+1) throw new Error('保存凭据与原请求不一致')
}

async function lookup(library:string, id:PageId, pending:Pending) {
  const {request}=pending
  // An intact request is necessary even when the core has no record of it:
  // otherwise a damaged local copy could become a different, valid edit.
  if (request.library!==library || request.id!==id || pending.digest!==await digest(request)) {
    throw new Error('待核保存记录已损坏，不能重试')
  }
  const result=await invoke<Receipt|NotAccepted|null>('lookup_save',{request})
  if (result===null) return null
  if ('notAccepted' in result) {
    if (result.library!==library || result.id!==id || result.requestId!==request.requestId ||
        result.base!==request.base || typeof result.notAccepted!=='string' || !result.notAccepted) {
      throw new Error('未受理结果与原请求不一致')
    }
  } else checkReceipt(result,request)
  return result
}

function reason(error:unknown) {
  return error && typeof error==='object' && 'message' in error ? String(error.message) : String(error)
}

const retryHint='未找到凭据。重试只会提交上次保存的内容，后续输入仍需另存。'
const storageWarning='无法更新本机草稿，未保存的输入可能只在内存中，请勿直接退出。'
const cleanupWarning='无法清除重复的本机草稿，请重试。'
const traceWarning='正文与草稿相同，但无法核实编辑轨迹。'

// A decodable trace with the right length can still describe a different draft.
// Never preview positions or submit edits unless they reproduce the text.
function draftTrace(raw:unknown,text:string,base:string) {
  const trace=loadChanges(raw,text.length)
  if (!trace || trace.length!==base.length) return
  const doc=Text.of(base.split('\n'))
  try {
    if (trace.apply(doc).toString()===text) return trace
  } catch {
    // Keep the raw draft for review, just like an unreadable JSON trace.
  }
}

function unchangedTrace(raw:unknown, trace:ChangeSet|undefined) {
  return raw===undefined || (trace!==undefined && !shifted(trace))
}

type DocumentOptions = {
  drafts?:typeof draft
  onSave?:(result:'confirmed'|'unknown')=>void
}

export async function openDocument(library:string, id:PageId, {drafts=draft,onSave}:DocumentOptions={}) {
  let warning=''
  let readable=true
  let recovery=await drafts(library,id).catch(()=>{
    readable=false
    warning='无法读取本机草稿，退出前请先手动保存。'
    return undefined
  })
  const pending=shallowRef(recovery?.pending)
  let retry=false
  let confirmedCopy=false
  if (recovery && pending.value) {
    let confirmed=false
    try {
      const result=await lookup(library,id,pending.value)
      if (result && 'notAccepted' in result) {
        // The original request was invalid, so changes still refer to the
        // saved baseline; only the post-submit trace is no longer needed.
        recovery={...recovery,pending:undefined,tail:undefined}
        pending.value=undefined
        warning='上次保存未受理：'+result.notAccepted+'。请恢复草稿后调整。'
        try { await drafts(library,id,recovery) } catch { warning=storageWarning }
      } else if (result) {
        const receipt=result
        confirmed=true
        const after=draftTrace(recovery.tail,recovery.text,pending.value.request.text)
        confirmedCopy=recovery.text===pending.value.request.text && unchangedTrace(recovery.tail,after)
        recovery={...recovery,revision:receipt.revision,pending:undefined,changes:recovery.tail,tail:undefined}
        pending.value=undefined
        try {
          await drafts(library,id,confirmedCopy ? null : recovery)
          if (confirmedCopy) recovery=undefined
          acknowledge(library,'note:'+id,receipt.requestId)
        } catch { warning=confirmedCopy ? cleanupWarning : storageWarning }
      } else {
        retry=true
        warning=retryHint
      }
    } catch (error) {
      warning=reason(error)+' · 上次保存尚未核实，请先恢复草稿。'
    }
    // The receipt may be confirmed before this tab even exists in the workspace.
    if (confirmed) onSave?.('confirmed')
    else if (pending.value) onSave?.('unknown')
  }
  let saved=await invoke<Note>('read_note',{library,id})
  saved.text=saved.text.replace(/\r\n?/g,'\n')
  let changes:ChangeSet|undefined=ChangeSet.empty(saved.text.length)
  let tail:ChangeSet|undefined
  const trace=recovery && draftTrace(recovery.changes,recovery.text,saved.text)
  const restored=recovery?.revision===saved.revision ? trace : undefined
  if (recovery?.revision===saved.revision && recovery.changes!==undefined && !trace && !warning) {
    warning='草稿编辑轨迹损坏，恢复后请核对引用位置。'
  }
  // A byte-identical copy is not a draft unless it still carries a request
  // or a moved (or unreadable) edit trace. Don't hide a slot until its
  // removal succeeds: it also guards remote reception and page organization.
  let reviewTrace=false
  if (readable && recovery && !pending.value && !confirmedCopy && recovery.text===saved.text) {
    if (unchangedTrace(recovery.changes,trace)) {
      try {
        await drafts(library,id,null)
        recovery=undefined
      } catch {
        warning=cleanupWarning
      }
    } else if (!restored) {
      // Dispatching identical bytes without their trace would make flush()
      // erase the only evidence of a move. Require an explicit choice.
      reviewTrace=true
      warning=traceWarning
    }
  }
  let baseline:Text|undefined
  // A failed startup lookup leaves two possible baselines. Preserve unreadable
  // same-text evidence until we know which one the next lookup confirms.
  let rawChanges:unknown, rawTail:unknown
  const current=shallowRef<Text>()
  let serialized:string|undefined
  let timer:number|undefined
  let lastWrite:Promise<unknown>=Promise.resolve()
  let discarding=false
  const page=shallowReactive({
    id, revision:saved.revision, assets:saved.assets.slice(),
    // A save takes snapshots before, during and after IPC. Flatten a large
    // immutable document only once; the next edit invalidates that string.
    get text(){ return current.value ? (serialized ??= current.value.toString()) : saved.text },
    get pending(){ return !!pending.value },
    dirty:false, writing:false, draftSaved:false, error:warning,
    retry,recovery,reviewTrace,
    impact:undefined as Impact|undefined,
    edit, restore, save, flush, discard, bindingRange,
  })

  // Preview one-based inclusive lines for both the margin and the citation
  // picker. Rust verifies the original edit trace before publishing changes.
  function bindingRange(binding:Binding) {
    if (binding.note!==id || binding.state!=='ok' || binding.revision!==page.revision) return
    const doc=current.value
    if (binding.kind==='page') return {first:1,last:doc?.lines ?? binding.end}
    if (binding.start<0 || binding.start>=binding.end) return
    if (!doc) return {first:binding.start+1,last:binding.end}
    if (!changes) return
    const base=baseline ??= Text.of(saved.text.split('\n'))
    if (binding.end>base.lines || changes.length!==base.length || changes.newLength!==doc.length) return
    // Stay on the original side of a newline inserted at either boundary.
    const from=changes.mapPos(base.line(binding.start+1).from,1)
    const to=changes.mapPos(base.line(binding.end).to,-1)
    if (from>=to) return
    return {first:doc.lineAt(from).number,last:doc.lineAt(to).number}
  }

  // A full-buffer replacement is not a user edit. In particular, replacing
  // empty text with empty text emits no change, but may still restore a tail.
  function restore(replace:(text:string)=>Text) {
    const draft=page.recovery
    if (!draft || page.reviewTrace) return
    // Inline images are resolved while the editor installs the draft.
    for (const item of draft.assets) if (!page.assets.some(a=>a.name===item.name)) page.assets.push(item)
    current.value=replace(draft.text)
    serialized=undefined
    changes=restored
    if (pending.value?.request) {
      const sent=pending.value.request.text
      tail=draftTrace(draft.tail,draft.text,sent)
      if (!trace && draft.text===saved.text) rawChanges=draft.changes
      if (!tail && draft.text===sent) rawTail=draft.tail
    }
    page.recovery=undefined
    return flush()
  }

  // Keep CodeMirror's immutable document until a draft or Ctrl+S needs bytes.
  function edit(doc:Text, delta:ChangeSet, image?:Asset) {
    if (page.recovery) return
    current.value=doc
    serialized=undefined
    changes=delta ? changes?.compose(delta) : undefined
    tail=delta ? tail?.compose(delta) : undefined
    page.impact=undefined
    if (image && !page.assets.some(item=>item.name===image.name)) page.assets.push(image)
    page.dirty=true
    page.draftSaved=false
    timer ??= window.setTimeout(flush,600)
  }

  function snapshot():Note {
    const text=page.text
    return {id, revision:saved.revision, text, assets:page.assets.filter(a=>text.includes('assets/'+a.name))}
  }

  // A close or discard must commit after every older write for this slot.
  // A failed write must not block the next attempt.
  function persist(buffer:Draft|null) {
    const write=()=>{
      // A failed read is not proof that no earlier pending save exists.
      if (!readable) throw new Error('原草稿未能读取')
      return drafts(library,id,buffer)
    }
    lastWrite=lastWrite.then(write,write)
    return lastWrite
  }

  async function flush() {
    window.clearTimeout(timer)
    timer=undefined
    if (page.recovery || discarding) return false
    const version=current.value
    const note=snapshot()
    page.dirty=!!pending.value || note.text!==saved.text || shifted(changes)
    if (!page.dirty) changes=ChangeSet.empty(saved.text.length)
    let buffer:Draft|null=page.dirty ? {...note,pending:pending.value,changes:changes?.toJSON(),tail:tail?.toJSON()} : null
    if (pending.value && buffer) {
      if (rawChanges!==undefined && note.text===saved.text) buffer.changes=rawChanges
      if (rawTail!==undefined && note.text===pending.value.request.text) buffer.tail=rawTail
    } else {
      if (!buffer && rawChanges!==undefined) {
        buffer={...note,changes:rawChanges}
        page.recovery=buffer
        page.reviewTrace=true
        page.error=traceWarning
      }
      rawChanges=rawTail=undefined
    }
    const write=persist(buffer)
    try {
      await write
      if (write===lastWrite && version===current.value) {
        page.draftSaved=!!buffer
        if (page.error===storageWarning) page.error=''
        return true
      }
    } catch {
      if (write===lastWrite && version===current.value) {
        page.draftSaved=false
        page.error=storageWarning
      }
    }
    return false
  }

  async function discard() {
    if (page.writing || pending.value || discarding) throw new Error('操作尚未完成，不能丢弃草稿。')
    discarding=true
    const version=current.value
    window.clearTimeout(timer)
    timer=undefined
    try {
      await persist(null)
    } catch {
      page.error='无法清除本机草稿，请保留当前页面后重试。'
      throw new Error(page.error)
    } finally {
      discarding=false
    }
    if (version!==current.value) {
      await flush()
      throw new Error('输入已变化，请重新确认是否丢弃。')
    }
    current.value=undefined
    serialized=undefined
    changes=ChangeSet.empty(saved.text.length)
    tail=undefined
    page.impact=undefined
    page.recovery=undefined
    page.reviewTrace=false
    page.assets=saved.assets.slice()
    page.dirty=false
    page.draftSaved=false
    page.error=''
  }

  async function save(confirmation?:string) {
    if (!page.dirty || page.writing || page.recovery || discarding) return
    if (confirmation && confirmation!==page.impact?.token) return
    page.impact=undefined
    page.writing=true
    page.error=''
    const retry=page.retry
    let confirmed:string|undefined
    page.retry=false
    try {
      let receipt:Receipt|null=null
      if (pending.value) {
        const result=await lookup(library,id,pending.value)
        if (result && 'notAccepted' in result) {
          pending.value=undefined
          tail=undefined
          page.error='上次保存未受理：'+result.notAccepted+'。请核对当前内容后重新保存。'
          return
        }
        receipt=result
        if (!receipt && !retry) {
          page.retry=true
          page.error=retryHint
          return
        }
      } else {
        const sent=snapshot()
        if (sent.text===saved.text && !shifted(changes)) return
        const assets=sent.assets.filter(item=>!saved.assets.some(a=>a.name===item.name))
        const request={library,id,requestId:crypto.randomUUID(),base:sent.revision,text:sent.text,assets,edits:editsOf(changes),confirmation,...previousReceipt(library,'note:'+id)}
        tail=ChangeSet.empty(sent.text.length)
        pending.value={request,digest:await digest(request)}
        await flush()
      }
      const {request}=pending.value
      if (!receipt) {
        try {
          receipt=await invoke<Receipt>('save_note',{request})
        } catch (error) {
          // A lookup failure (even a rejection) cannot settle an earlier write.
          if (error && typeof error==='object' && 'kind' in error && error.kind==='rejected') {
            pending.value=undefined
            if ('impact' in error && page.text===request.text && !shifted(tail)) page.impact=error.impact as Impact
            tail=undefined
          }
          throw error
        }
        checkReceipt(receipt,request)
      }
      if (receipt.revision>saved.revision) {
        const assets=[...saved.assets,...request.assets].filter(a=>request.text.includes('assets/'+a.name))
        saved={id,revision:receipt.revision,text:request.text,assets}
        baseline=undefined
        page.revision=receipt.revision
      }
      // A failed startup lookup can be followed by a successful read of the
      // very revision we confirm now. Its post-submit edits are still valid.
      if (receipt.revision===saved.revision && request.text===saved.text) {
        changes=tail
        rawChanges=rawTail
      }
      tail=undefined
      pending.value=undefined
      confirmed=receipt.requestId
    } catch (error) {
      page.error=reason(error)+(pending.value ? ' · 未确认保存，请核对原操作。' : '')
    } finally {
      // Write the latest buffer, not the frozen request: typing continues during IPC.
      const retained=await flush()
      if (confirmed && retained) acknowledge(library,'note:'+id,confirmed)
      page.writing=false
      if (confirmed) onSave?.('confirmed')
      else if (pending.value) onSave?.('unknown')
    }
  }
  return page
}

export type DocumentState=Awaited<ReturnType<typeof openDocument>>
