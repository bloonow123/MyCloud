import { invoke } from '@tauri-apps/api/core'
import { shallowReactive } from 'vue'
import type { Text, ChangeSet } from '@codemirror/state'
import type { Asset } from '../session'

export const titles = {welcome:'浮点数的有效精度', long:'数值计算手记', scratch:'随手记'}
export type PageId = keyof typeof titles
type Note = { id: PageId; revision: number; text: string; assets: Asset[] }

// D1 has a single, isolated sample library. Its recovery buffer belongs to
// this WebView profile, never to the published Markdown or a backup.
let database: Promise<IDBDatabase> | undefined
async function draft(id:PageId, value?:Note|null) {
  database ??= new Promise<IDBDatabase>((resolve,reject)=>{
    const open=indexedDB.open('mycloud-d1',1)
    open.onupgradeneeded=()=>open.result.createObjectStore('drafts')
    open.onsuccess=()=>resolve(open.result)
    open.onerror=()=>reject(open.error)
  })
  const db=await database
  return new Promise<Note|undefined>((resolve,reject)=>{
    const tx=db.transaction('drafts',value===undefined ? 'readonly' : 'readwrite')
    const store=tx.objectStore('drafts')
    const read=value===undefined ? store.get(id) : undefined
    if (value===null) store.delete(id)
    else if (value) store.put(value,id)
    tx.oncomplete=()=>resolve(read?.result)
    tx.onabort=()=>reject(tx.error)
  })
}

export async function openDocument(id:PageId) {
  let saved=await invoke<Note>('read_note',{id})
  let warning=''
  const recovery=await draft(id).catch(()=>{
    warning='无法读取本机草稿，退出前请先手动保存。'
    return undefined
  })
  let current:Text|undefined
  let timer:number|undefined
  const page=shallowReactive({
    id, revision:saved.revision, assets:saved.assets.slice(),
    get text(){ return current?.toString() ?? saved.text },
    dirty:false, writing:false, draftSaved:false, error:warning,
    recovery:recovery?.text===saved.text ? undefined : recovery,
    edit, save, flush,
  })

  // Keep CodeMirror's immutable document until a draft or Ctrl+S needs bytes.
  function edit(doc:Text, _changes:ChangeSet, image?:Asset) {
    current=doc
    if (image && !page.assets.some(item=>item.name===image.name)) page.assets.push(image)
    page.dirty=true
    page.draftSaved=false
    timer ??= window.setTimeout(flush,600)
  }

  function snapshot():Note {
    const text=page.text
    return {id, revision:saved.revision, text, assets:page.assets.filter(a=>text.includes('assets/'+a.name))}
  }

  async function flush(pending=page.dirty ? snapshot() : null) {
    window.clearTimeout(timer)
    timer=undefined
    if (page.recovery) return
    const version=current
    if (!page.writing && pending?.text===saved.text) {
      page.dirty=false
      pending=null
    }
    try {
      await draft(id,pending)
      if (version===current) page.draftSaved=!!pending
    } catch {
      page.error='无法保存恢复草稿，请先手动保存。'
    }
  }

  async function save() {
    if (!page.dirty || page.writing || page.recovery) return
    page.writing=true
    page.error=''
    const version=current
    const sent=snapshot()
    try {
      await flush(sent)
      const assets=sent.assets.filter(item=>!saved.assets.some(a=>a.name===item.name))
      const result=await invoke<Note>('save_note',{id,base:sent.revision,text:sent.text,assets})
      if (result.id!==id || result.text!==sent.text) throw new Error('回读的正文与本次保存不一致')
      saved=result
      page.revision=saved.revision
      page.dirty=current!==version
      page.error=''
      await flush()
    } catch (error) {
      page.error=String(error)+' · 未确认保存，请保留输入并核对。'
    } finally {
      page.writing=false
    }
  }
  return page
}

export type DocumentState=Awaited<ReturnType<typeof openDocument>>
