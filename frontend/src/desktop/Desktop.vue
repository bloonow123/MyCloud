<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, onMounted, onUnmounted, ref, shallowReactive, shallowRef, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  ArrowLeft, ArrowUpRight, Cloud, Copy, Trash2, Check, ChevronDown, ChevronRight, CodeXml, FileText,
  HardDrive, Network, PanelLeft, PanelLeftClose, Plus, Save, Search, Settings, X,
} from '@lucide/vue'
import { createEditor, outline, pageLink, pointLink, type Heading } from '../editor'
import { setPagePoints, type PagePoint } from '../knowledgeMargin'
import { cleanName, resolveCapture, type CaptureSource } from '../capture'
import type { Binding } from '../points'
import EditorTools from './EditorTools.vue'
import PageTree from '../PageTree.vue'
import PageDialog from '../PageDialog.vue'
import PointDialog from '../PointDialog.vue'
import CitationDialog, {type OriginChoice} from '../CitationDialog.vue'
import { refreshPointLinks } from '../live'
import type { Change } from '../tree'
import type { Backlink } from '../session'
import { desktopCall, desktopLibrary } from './api'
import { useDesktopPoints } from './points'
import { hasPendingChange } from './receipts'
import { useVisits } from '../visits'
import { refreshEmbeds } from '../embeds'
import { locate, type Destination } from '../searchNavigation'
import SearchDialog from '../SearchDialog.vue'
import ReferenceDialog from '../ReferenceDialog.vue'
import OrganizeDialog from '../OrganizeDialog.vue'
import { useDesktopTree } from './tree'
import { checkPurgeDrafts, firstDraft, openDocument, type DocumentState, type PageId } from './document'
import LibraryPicker from './LibraryPicker.vue'
import { sameRevision, useVault, type Library } from './vault'
import VaultDialog from './VaultDialog.vue'
import TypographyDialog from './TypographyDialog.vue'
import { loadTypography, typographyStyle } from './typography'

const Knowledge=defineAsyncComponent(()=>import('../Knowledge.vue'))
const knowledgeView=ref<InstanceType<typeof Knowledge>>()
const library=shallowRef<Library>()
const vaultDialog=ref<InstanceType<typeof VaultDialog>>()
const tree=useDesktopTree(async (library,id)=>{
  const info=await desktopCall<{id:string;orphanAssets:number}>(library,'organize.purge',{id})
  if (info.id!==id) throw new Error('页面已变化。')
  await checkPurgeDrafts(library,id,info.orphanAssets,()=>unsafe.value,key=>byId.value.get(key)?.title)
},changeSaved)
const {notes,byId,busy,pending,retry,warning}=tree
const pageDialog=ref<InstanceType<typeof PageDialog>>()
const citation=ref<InstanceType<typeof CitationDialog>>()
const pointDialog=ref<InstanceType<typeof PointDialog>>()
const dialogManaging=ref(false)
const pointEditing=ref(false)
const managing=computed(()=>dialogManaging.value || pointEditing.value)
const hasSelection=ref(false)
const selectionMenu=shallowRef<{x:number; y:number}>()
const tabs=ref<HTMLElement>()
const childList=ref<HTMLDetailsElement>()
const searchDialog=ref<InstanceType<typeof SearchDialog>>()
const reference=ref<InstanceType<typeof ReferenceDialog>>()
const organize=ref<InstanceType<typeof OrganizeDialog>>()
const links=ref<HTMLDialogElement>()
const impact=ref<HTMLDialogElement>()
const confirmation=ref<HTMLDialogElement>()
const promptText=ref('')
const backlinks=shallowRef<Backlink[]>([])
const points=shallowRef<ReturnType<typeof useDesktopPoints>>()
const pointSession=ref(0)
const selectedPoint=ref<string>()
const mountedKnowledge=ref(false)
const knowledge=ref(false)
type ReturnTarget = {kind:'page'; id:string; restore:()=>void} | {kind:'map'; id:string}
const previousPage=shallowRef<ReturnTarget>()
let navigation=0
const picking=ref(true)
const switching=ref(true)
const selectionError=ref('')
const pages=shallowReactive(new Map<PageId,DocumentState>())
const editors=new Map<PageId,ReturnType<typeof createEditor>>()
const active=shallowRef<DocumentState>()
const editor=computed(()=>active.value && editors.get(active.value.id))
const sidebar=ref(true)
const settingsOpen=ref(false)
const typography=shallowRef(loadTypography())
const source=ref(false)
const replacing=ref(false)
const host=ref<HTMLElement>()
const imageInput=ref<HTMLInputElement>()
const headings=shallowRef<Heading[]>([])
const line=ref(1)
const lines=ref(1)
const editorStyle=computed(()=>({
  ...typographyStyle(typography.value),
  // Reserve the document's digits, not the current viewport's, to avoid a shift on scroll.
  '--margin-digits':Math.max(3,String(lines.value).length),
}))
const opening=ref(false)
const reading=ref(false)
const failure=ref('')
const message=ref('')
const closing=ref<HTMLDialogElement>()
const closingPage=shallowRef<DocumentState>()
const recovering=ref(false)
const outlineOpen=ref(true)
const knowledgeOpen=ref(true)
// Filter the library once per page/snapshot, not on every keystroke.
const boundPoints=computed(()=>{
  const id=active.value?.id
  return id ? points.value?.points.value.filter(p=>p.binding?.note===id) ?? [] : []
})
const pagePoints=computed<PagePoint[]>((previous)=>{
  const page=active.value
  if (!page) return []
  const rows=boundPoints.value.map(({id,name,binding},i)=>({
    id,name,hue:(166+i*137)%360,range:page.bindingRange(binding!),
  }))
  rows.sort((a,b)=>(a.range?.first ?? Infinity)-(b.range?.first ?? Infinity))
  // Most input stays on the same line. Do not issue a second editor
  // transaction unless the actual margin or sidebar changed.
  if (previous?.length===rows.length && rows.every((row,i)=>{
    const old=previous[i]
    return old.id===row.id && old.name===row.name && old.hue===row.hue &&
      old.range?.first===row.range?.first && old.range?.last===row.range?.last
  })) return previous
  return rows
})
watch([editor,pagePoints],([entry,items])=>{
  entry?.view.dispatch({effects:setPagePoints.of(items)})
},{flush:'post'})
const currentHeading=computed(()=>{
  const at=line.value
  for (let i=headings.value.length-1;i>=0;i--) {
    if (headings.value[i].line<=at) return headings.value[i].line
  }
})
const children=computed(()=>notes.value.filter(n=>n.parent===active.value?.id))
const treeBlocked=computed(()=>busy.value || !!pending.value || opening.value || recovering.value)
const waitingForTree=computed(()=>{
  const command=pending.value?.command
  return (command?.action==='delete' || command?.action==='extract') && command.id===active.value?.id
})
let outlineTimer:number|undefined
let toastTimer:number|undefined

function warn(text:string) {
  message.value=text
  clearTimeout(toastTimer)
  toastTimer=window.setTimeout(()=>message.value='',3600)
}

function refreshOutline() {
  const doc=editor.value?.view.state.doc
  // Don't add thousands of sidebar nodes to a long-document benchmark.
  headings.value=doc && doc.lines<3000 ? outline(doc.toString()) : []
}

function flushActiveDraft() {
  const page=active.value
  if (page?.dirty && !page.draftSaved) void page.flush()
}

// The tab strip also shrinks when the sidebar opens or the save label changes.
watch([tabs,active,notes],([strip],_previous,onCleanup)=>{
  const selected=strip?.querySelector('.chosen')
  if (!strip || !selected) return
  const observer=new ResizeObserver(()=>selected.scrollIntoView({block:'nearest',inline:'nearest'}))
  observer.observe(strip)
  observer.observe(selected)
  onCleanup(()=>observer.disconnect())
},{flush:'post'})

async function openNote(id:PageId,explicit=true) {
  if (opening.value || !library.value || recovering.value) return
  if (!byId.value.has(id)) return warn('页面不在当前知识库中。')
  navigation++
  if (active.value?.id!==id) flushActiveDraft()
  opening.value=true
  failure.value=''
  try {
    let page=pages.get(id)
    if (!page) {
      page=await openDocument(library.value.id,id,{onSave:noteSaved})
      const entry=createEditor(host.value!,page,typography.value.paragraphGap,(view,changed)=>{
        if (view!==editor.value?.view) return
        line.value=view.state.doc.lineAt(view.state.selection.main.head).number
        lines.value=view.state.doc.lines
        hasSelection.value=!view.state.selection.main.empty
        if (selectionMenu.value) selectionMenu.value=undefined
        if (changed) {
          clearTimeout(outlineTimer)
          if (lines.value<3000) outlineTimer=window.setTimeout(refreshOutline,350)
          else if (headings.value.length) headings.value=[]
        }
      },warn,openReference,repair,()=>pickLink(true),confirmReference,{
        resolve:id=>points.value?.resolve(id),
        open:openPointLink,
      })
      editors.set(id,entry)
      pages.set(id,page)
    }
    knowledge.value=false
    if (childList.value && active.value?.id!==id) childList.value.open=false
    for (const [key,entry] of editors) entry.view.dom.hidden=key!==id
    active.value=page
    reading.value=explicit
    await nextTick()
    const entry=editors.get(id)!
    source.value=entry.view.dom.classList.contains('raw')
    entry.measure(typography.value.paragraphGap)
    refreshVisible()
    const state=entry.view.state
    line.value=state.doc.lineAt(state.selection.main.head).number
    lines.value=state.doc.lines
    hasSelection.value=!state.selection.main.empty
    selectionMenu.value=undefined
    refreshOutline()
    if (!page.recovery) entry.focus()
  } catch (error) {
    failure.value=String(error)
  } finally {
    opening.value=false
  }
}

// Hidden tabs remeasure on activation, without rebuilding their edit sessions.
watch([typography,settingsOpen],()=>{
  editor.value?.measure(typography.value.paragraphGap)
}, {flush:'post'})

async function closeSettings() {
  settingsOpen.value=false
  await nextTick()
  if (!active.value?.recovery) editor.value?.view.focus()
}

function toggleSource() {
  source.value=!source.value
  editor.value?.setSource(source.value)
}

function toggleReplace() {
  replacing.value=!replacing.value
  nextTick(()=>{
    const field=replacing.value?'replace':'search'
    editor.value?.view.dom.querySelector<HTMLInputElement>(`.cm-search input[name=${field}]`)?.focus()
  })
}

async function recover(useDraft:boolean) {
  if (recovering.value) return
  const page=active.value!, view=editor.value!.view
  recovering.value=true
  try {
    if (useDraft) {
      await page.restore(text=>{
        view.dispatch({changes:{from:0,to:view.state.doc.length,insert:text},userEvent:'input'})
        return view.state.doc
      })
    } else await page.discard()
    await nextTick()
    view.focus()
  } catch(error) {
    warn(String(error))
  } finally {
    recovering.value=false
  }
}

// The desktop shell replaces window.confirm with an asynchronous command.
// Use the same modal boundary as the other editor actions, including Escape.
function confirmReference(message:string):Promise<boolean> {
  const modal=confirmation.value!
  if (modal.open) return Promise.resolve(false)
  promptText.value=message
  modal.returnValue=''
  modal.showModal()
  return new Promise(resolve=>modal.addEventListener('close',()=>resolve(modal.returnValue==='yes'),{once:true}))
}

function pickLink(trigger=false) {
  const original=editor.value
  if (!original || active.value?.recovery || picking.value || knowledge.value) return
  const {doc,selection}=original.view.state
  void reference.value?.open({mode:'insert',accept(markdown,embed){
    if (original!==editor.value || original.view.state.doc!==doc || !original.view.state.selection.eq(selection)) {
      return warn('编辑位置已变，请重新插入。')
    }
    original.insertLink(markdown,embed,trigger)
  }})
}

async function pickCitation() {
  const original=editor.value, page=active.value, model=points.value, lib=library.value
  if (!original || !page || !model || !lib || page.recovery || treeBlocked.value || locked.value) return
  if (model.pending.value || model.busy.value) return warn('请先在知识云图中核对上次操作。')
  if (page.writing || page.pending) return warn('请先确认本次保存。')
  if (!original.canCite()) return warn('请把光标移到链接、图片、代码、公式和 HTML 之外的正文。')
  const ticket=++navigation
  const {doc,selection}=original.view.state
  const revision=page.revision
  const current=()=>ticket===navigation && lib===library.value && !treeBlocked.value && !locked.value &&
    !leaving.value && !picking.value && !knowledge.value && !page.writing && !page.pending &&
    original===editor.value && doc===original.view.state.doc && selection.eq(original.view.state.selection)
  const {head}=selection.main
  try {
    await model.refresh()
    if (!current() || page.revision!==revision || document.querySelector('dialog[open]')) return
    const row=doc.lineAt(head).number
    const candidates=boundPoints.value.filter(p=>{
      const range=page.bindingRange(p.binding!)
      return range && row>=range.first && row<=range.last
    })
    const choices:OriginChoice[]=[]
    if (!candidates.length) {
      if (page.dirty) {
        const confirmed=await confirmReference('当前位置还没有知识点。要先保存这篇笔记，再选择引用起点吗？')
        if (!confirmed || !current() || page.revision!==revision) return
        await saveCurrent()
        if (current() && !page.dirty && !page.impact) return pickCitation()
        return
      }
      const source=await desktopCall<CaptureSource>(lib.id,'targets',{id:page.id})
      if (!current() || source.id!==page.id || source.revision!==revision ||
          page.revision!==revision || document.querySelector('dialog[open]')) return
      if (!source.text.trim()) return warn('请先写下并保存原文，再创建引用起点。')
      const title=byId.value.get(page.id)!.title
      const row=doc.lineAt(head)
      const start=row.number-1
      const local=resolveCapture(source,title,{start,end:start+1,text:row.text})
      if (!('blank' in local) && local.binding?.anchor) {
        choices.push({label:'当前位置',name:local.name ?? title,binding:local.binding})
      }
      for (const item of source.choices) {
        if (item.kind!=='section' || item.start>start || item.end<=start ||
            choices.some(c=>c.binding.start===item.start && c.binding.end===item.end)) continue
        choices.push({label:item.label,name:cleanName(item.label,title),binding:{
          title, note:page.id, anchor:crypto.randomUUID().replaceAll('-',''), kind:'range',
          revision,state:'ok',start:item.start,end:item.end,
        }})
      }
      choices.push({label:'整个页面',name:title,binding:{
        title,note:page.id,anchor:null,kind:'page',start:0,end:doc.lines,revision,state:'ok',
      }})
    }
    await citation.value?.open({candidates,choices,current:()=>current() && revision===page.revision,
      accept(from,to,embed) {
        original.insertLink(pointLink(from,to.id,to.name,embed),embed)
      },
    })
  } catch(e) {
    if (current()) warn(e instanceof Error ? e.message : '未能核实知识，请重试。')
  }
}

async function openPointLink(id:string) {
  const model=points.value
  if (!model || locked.value || picking.value || document.querySelector('dialog[open]')) return
  const ticket=++navigation
  try {
    await model.refresh()
    if (ticket!==navigation || model!==points.value || document.querySelector('dialog[open]')) return
    const point=model.resolve(id)
    if (!point) return warn('未找到引用终点，请检查知识引用。')
    const b=point.binding
    if (!b || b.state!=='ok') return showKnowledge(point.id)
    await navigate({id:b.note,revision:b.revision},b.start)
  } catch {
    if (ticket===navigation) warn('未能核对引用终点，请刷新后重试。')
  }
}

function copyReference() {
  selectionMenu.value=undefined
  const page=active.value
  if (!page || !editor.value) return
  if (unsafe.value.has(page.id)) return warn('请先保存来源页，再复制引用。')
  const {doc,selection}=editor.value.view.state
  const {from,to}=selection.main
  void reference.value?.open({mode:'copy',id:page.id,revision:page.revision,
    start:doc.lineAt(from).number-1,end:doc.lineAt(to>from?to-1:to).number})
}

async function collectPoint(id?:string, forceWhole=false) {
  selectionMenu.value=undefined
  const current=library.value, model=points.value
  if (!current || !model || treeBlocked.value || locked.value || picking.value) return
  if (model.busy.value || model.pending.value) return warn('知识云图有待核操作，请先打开知识云图核对。')
  const pageId=id ?? active.value?.id
  if (!pageId) return
  const meta=byId.value.get(pageId)
  if (!meta) return warn('页面不在当前知识库中。')
  const saveFirst=()=>warn('请先按 Ctrl+S 保存「'+meta.title+'」，再收为知识点。')
  if (unsafe.value.has(pageId)) return saveFirst()
  // Ctrl+S updates the editor, not the tree. For a closed tab, targets reads
  // the latest saved revision under the library lock.
  const page=pages.get(pageId), revision=page?.revision
  const state=id ? undefined : editor.value?.view.state
  let range
  if (!forceWhole && state && !state.selection.main.empty) {
    const {from,to}=state.selection.main
    const text=state.sliceDoc(from,to)
    if (!text.trim()) return warn('空白内容不能作为知识点依据。')
    range={start:state.doc.lineAt(from).number-1,end:state.doc.lineAt(to-1).number,text}
  }
  const ticket=++navigation
  if (!page) {
    try {
      const stored=await firstDraft(current.id,pageId)
      if (ticket!==navigation || current!==library.value) return
      if (stored) return warn('「'+meta.title+'」有未保存草稿，请先打开并保存后再收为知识点。')
    } catch {
      return warn('无法核实本机草稿，已暂停创建知识点。')
    }
  }
  try {
    const [,targetSource]=await Promise.all([
      model.refresh(),
      desktopCall<CaptureSource>(current.id,'targets',{id:pageId}),
    ])
    if (ticket!==navigation || current!==library.value || treeBlocked.value || locked.value ||
        picking.value || knowledge.value || leaving.value || document.querySelector('dialog[open]')) return
    if (unsafe.value.has(pageId)) return saveFirst()
    if (targetSource.id!==pageId || byId.value.get(pageId)!==meta || pages.get(pageId)!==page ||
        (page && (page.revision!==revision || targetSource.revision!==revision))) {
      return warn('来源已变化，请刷新后再收为知识点。')
    }
    const now=editor.value?.view.state
    if (state && (!now || state.doc!==now.doc || !state.selection.eq(now.selection))) {
      return warn('编辑内容或选区已变化，请重新收为知识点。')
    }
    const seed=resolveCapture(targetSource,meta.title,range)
    if ('blank' in seed) return warn('空白内容不能作为知识点依据。')
    await pointDialog.value?.open(undefined,false,seed)
  } catch (e) {
    if (ticket===navigation) warn(e instanceof Error ? e.message : '无法读取来源内容，请重试。')
  }
}

function bindEvidence(add:(item:Binding)=>void,current?:Binding) {
  void reference.value?.open({mode:'evidence',accept:add,current})
}

function pointSaved(id:string) {
  selectedPoint.value=id
  const name=points.value?.byId.value.get(id)?.name
  warn(name ? '已保存知识点「'+name+'」' : '知识点已保存')
}

function openSelectionMenu(event:MouseEvent) {
  if (!active.value || active.value.recovery || !editor.value) return
  const {from,to}=editor.value.view.state.selection.main
  if (to<=from) { selectionMenu.value=undefined; return }
  event.preventDefault()
  const x=Math.min(event.clientX,window.innerWidth-196)
  const y=Math.min(event.clientY,window.innerHeight-168)
  selectionMenu.value={x:Math.max(8,x),y:Math.max(8,y)}
}

async function copySelectedText() {
  const view=editor.value?.view
  selectionMenu.value=undefined
  if (!view) return
  const {from,to}=view.state.selection.main
  if (to<=from) return
  try {
    await navigator.clipboard.writeText(view.state.sliceDoc(from,to))
  } catch {
    warn('复制失败，请选中文字后按 Ctrl+C 复制。')
  }
}

function dismissSelectionMenu() {
  if (selectionMenu.value) selectionMenu.value=undefined
}

function repair(id:string,anchor:string) {
  void reference.value?.open({mode:'repair',id,anchor})
}

function refreshVisible() {
  if (editor.value && !knowledge.value) {
    refreshPointLinks(editor.value.view)
    refreshEmbeds(editor.value.view)
  }
}

function repaired() {
  // An ordinary link can share its anchor with a knowledge point.
  refreshPointModel()
  refreshVisible()
  vault.committed()
}

function showKnowledge(id?:string) {
  if (opening.value || picking.value) return
  navigation++
  flushActiveDraft()
  if (previousPage.value?.kind==='map') previousPage.value=undefined
  if (id) selectedPoint.value=id
  mountedKnowledge.value=knowledge.value=true
}

async function goBack() {
  const page=previousPage.value
  if (!page || opening.value) return
  if (page.kind==='map') return showKnowledge()
  previousPage.value=undefined
  if (!pages.has(page.id)) return
  await openNote(page.id)
  if (active.value?.id===page.id) page.restore()
}

async function navigate(hit:Destination, start?:number) {
  if (opening.value || picking.value) return
  if (!byId.value.has(hit.id)) return warn('目标不在当前页面树中，请核对回收站。')
  const original=active.value
  const view=editor.value?.view
  if (original && view && !knowledge.value) {
    const {doc,selection}=view.state
    const scroll=view.scrollSnapshot()
    previousPage.value={kind:'page',id:original.id,restore(){
      if (editor.value?.view===view && view.state.doc===doc) view.dispatch({selection,effects:scroll})
    }}
  }
  const fromMap=knowledge.value
  await openNote(hit.id)
  const page=active.value,entry=editor.value
  if (!page || page.id!==hit.id || !entry || failure.value) {
    if (fromMap) warn(failure.value || '无法读取原文。')
    return
  }
  // The mounted map retains its viewport, selection and filter until the library changes.
  if (fromMap) previousPage.value={kind:'map',id:page.id}
  const stale=unsafe.value.has(page.id)
  if (start!==undefined) {
    if (stale || hit.revision!==page.revision || !Number.isInteger(start) || start<0 || start>=entry.view.state.doc.lines) {
      return warn('原文版本或草稿已变化，已保留原位置，请先核对。')
    }
    entry.jump(start+1)
  } else {
    const detail=locate(entry.view,{revision:page.revision,status:stale?'dirty':'clean'},hit)
    if (detail) warn(detail)
  }
}

async function openReference(id:string,anchor?:string) {
  if (!anchor) return navigate({id})
  const ticket=++navigation
  try {
    const data=await desktopCall<{id:string;anchor:string;state:string;revision:number;start:number}>(
      desktopLibrary.value,'preview',{id,anchor})
    if (ticket!==navigation || document.querySelector('dialog[open]')) return
    if (data.id!==id || data.anchor!==anchor) throw new Error()
    if (data.state==='missing' || data.state==='unresolved') {
      if (byId.value.has(id) && await confirmReference('此范围已失效，是否重新定位共用此锚点的引用？')) repair(id,anchor)
      else warn('暂时无法核实原文位置。')
      return
    }
    if (!Number.isSafeInteger(data.start)) throw new Error()
    await navigate({id,revision:data.revision},data.start)
  } catch { if (ticket===navigation) warn('无法核实引用来源，原页保持不变。') }
}

async function showBacklinks() {
  const page=active.value
  if (!page) return
  const ticket=++navigation
  try {
    const data=await desktopCall<{items:Backlink[]}>(desktopLibrary.value,'backlinks',{id:page.id})
    if (ticket!==navigation || document.querySelector('dialog[open]')) return
    backlinks.value=data.items
    links.value?.showModal()
  } catch (e) {warn(String(e))}
}

function sourceLabel(item:Backlink) {
  if (item.point) {
    if (!item.anchor) return '知识点 · 整页依据'
  }
  return (item.point?'知识点':item.embed?'嵌入':'链接')+' · 第 '+(item.line+1)+' 行'
}

function followBacklink(item:Backlink) {
  links.value?.close()
  if (item.point) showKnowledge(item.id)
  else void navigate({id:item.id,revision:item.revision},item.line)
}

async function saveCurrent(confirmed=false) {
  const page=active.value
  if (!page) return
  const token=page.impact?.token
  if (confirmed) {
    impact.value?.close()
    if (!token) return
  }
  await page.save(confirmed?token:undefined)
  if (page===active.value && page.impact && !document.querySelector('dialog[open]')) impact.value?.showModal()
}

async function openOrganizer(mode:'extract'|'delete',id:string) {
  const current=library.value
  if (!current || treeBlocked.value || locked.value) return
  const ticket=++navigation
  if (!unsafe.value.has(id)) {
    try {
      const stored=await firstDraft(current.id,id)
      if (ticket!==navigation || current!==library.value || treeBlocked.value || locked.value ||
          picking.value || knowledge.value || document.querySelector('dialog[open]')) return
      if (stored) return warn('「'+byId.value.get(id)?.title+'」有本机草稿，请先打开该页并处理草稿。')
    } catch {
      return warn('无法核实本机草稿，已暂停页面整理。')
    }
  }
  organize.value?.open({mode,id})
}

async function organized(change:Change,id:string) {
  if (change.action==='delete' || change.action==='extract') {
    const old=pages.get(change.id)
    if (old) {
      if (unsafe.value.has(old.id)) return warn('变更已完成，原标签仍有修改，请保留草稿后核对。')
      await removeTab(old)
      if (change.action==='extract') await openNote(old.id)
    }
  }
  if (change.action!=='delete' && change.action!=='purge' && byId.value.has(id)) await openNote(id)
  refreshVisible()
}

async function created(id:string,link:boolean) {
  const child=byId.value.get(id)
  // Only the original successful dialog still owns its cursor. Recovery may
  // establish that the page exists, but must never insert at a guessed position.
  if (link && child && child.parent===active.value?.id && !active.value.recovery) {
    editor.value?.insertLink(pageLink(id,child.title))
  }
  await openNote(id)
}

async function reconcileTree() {
  const result=await tree.submit()
  if (!result) return
  if (result.command.action==='create') await openNote(result.id)
  else await organized(result.command,result.id)
}

function insertImage() {
  const input=imageInput.value!
  if (input.files?.length) void editor.value?.insertImage(input.files[0]).catch(()=>warn('读取图片失败，请重新选择。'))
  input.value=''
}

function keydown(event:KeyboardEvent) {
  if (selectionMenu.value && event.key==='Escape') {
    event.preventDefault()
    selectionMenu.value=undefined
    return
  }
  if (locked.value || picking.value || leaving.value || event.isComposing || document.querySelector('dialog[open]')) return
  const key=event.key.toLowerCase()
  const modifier=event.ctrlKey || event.metaKey
  if (modifier && key===',' && !knowledge.value && !opening.value) {
    event.preventDefault()
    settingsOpen.value=true
    return
  }
  if (knowledge.value) {
    if (modifier && (key==='p' || key==='k')) {
      event.preventDefault()
      knowledgeView.value?.focus()
    }
    return
  }
  if (event.altKey && event.key==='ArrowLeft' && previousPage.value) {
    event.preventDefault()
    void goBack()
    return
  }
  if (!modifier || !['s','/','w','n','tab','p','k','f'].includes(key)) return
  if ((key==='f' || key==='k') && event.defaultPrevented) return
  event.preventDefault()
  if (opening.value || recovering.value) return
  if (key==='k' && event.altKey) return void pickCitation()
  if (key==='p' || key==='k') return searchDialog.value?.open()
  if (key==='n') {
    if (!treeBlocked.value) pageDialog.value?.open({kind:'create',parent:null})
    return
  }
  if (!active.value) return
  if (key==='w') return askClose(active.value)
  if (key==='tab') {
    const ids=[...pages.keys()]
    void openNote(ids[(ids.indexOf(active.value.id)+(event.shiftKey?-1:1)+ids.length)%ids.length])
    return
  }
  if (active.value.recovery || waitingForTree.value) return
  if (key==='f') editor.value?.run('find')
  else if (key==='/') toggleSource()
  else void saveCurrent()
}

const dirty=computed(()=>[...pages.values()].filter(page=>page.dirty))
const dirtyIds=computed(()=>new Set(dirty.value.map(p=>p.id)))
const saving=computed(()=>[...pages.values()].some(page=>page.writing))
const leaving=ref(false)
const unresolved=computed(()=>dirty.value.some(page=>page.pending))

const unsafe=computed(()=>new Set([...pages.values()].filter(p=>p.dirty || p.pending || p.recovery || p.writing).map(p=>p.id)))
useVisits(()=>reading.value && !picking.value && !switching.value && !managing.value && !settingsOpen.value && !knowledge.value &&
  !closingPage.value && !active.value?.recovery ? active.value?.id : undefined)
const vault=useVault({
  current:()=>library.value?.id ?? null,
  beforeJoin:keepDrafts,
  async load(selected) {
    vaultDialog.value?.dismiss()
    await showLibrary(selected)
  },
  paused:()=>picking.value || switching.value || leaving.value || !!closing.value?.open || !!document.querySelector('dialog.vault-dialog[open]'),
  blocked() {
    if (unsafe.value.size) return '请先保存或处理本机草稿，再接收远端变更。'
    if (busy.value || pending.value || points.value?.busy.value || points.value?.pending.value ||
        !library.value || hasPendingChange(library.value.id)) {
      return '请先核对页面树和知识云图中的操作。'
    }
    if (picking.value || switching.value || leaving.value || opening.value || recovering.value || managing.value ||
        knowledge.value || document.querySelector('dialog[open]:not(.vault-dialog)') || editor.value?.view.composing) {
      return '远端有新版本，请返回编辑区后接收。'
    }
    return ''
  },
  async draft(id) {
    const key=await firstDraft(id)
    if (!key) return
    const page=byId.value.get(key)
    if (page) return '「'+page.title+'」有本机草稿，请先打开该页，保存或丢弃草稿后再接收。'
    const trash=await desktopCall<{notes:{id:string;title:string}[]}>(id,'organize.trash')
    const title=trash.notes.find(item=>item.id===key)?.title
    return title
      ? '「'+title+'」有本机草稿，请先到回收站恢复原页并处理草稿。'
      : '已移除的页面仍有本机草稿，请先核对回收站或清理遗留草稿。'
  },
})
const {locked,running,badge,unverified,transferring}=vault
const waitingForVault=computed(()=>!!running.value && !transferring.value)
const switchBlocked=computed(()=>switching.value || waitingForVault.value || locked.value ||
  opening.value || saving.value || busy.value || points.value?.busy.value || recovering.value)
const uploadNotice=ref<HTMLDialogElement>()
const deferred=ref(false)
watch(vault.incoming,()=>{deferred.value=false})
watch(locked,lockedNow=>{
  if (!lockedNow && !picking.value && !active.value?.recovery && !document.querySelector('dialog[open]')) editor.value?.view.focus()
},{flush:'post'})

function refreshPointModel() {
  const model=points.value
  if (model) void model.refresh().catch(()=>{if (model===points.value) warn('知识引用暂时无法更新，请打开云图刷新。')})
}
function noteSaved(result:'confirmed'|'unknown') {
  if (result==='unknown') return vault.invalidate()
  vault.committed()
  refreshPointModel()
  refreshVisible()
}
// A snapshot can change on receive, or stay unchanged after a lost reply.
// Only a local operation's outcome tells us whether to discard the last sync check.
function changeSaved(id:string,result:'confirmed'|'unknown') {
  if (id!==library.value?.id || locked.value || switching.value) return
  if (result==='unknown') return vault.invalidate()
  vault.committed()
}
watch(()=>points.value?.points.value,refreshVisible,{flush:'post'})
watch(tree.version,()=>{
  if (!locked.value && !switching.value) refreshPointModel()
})

async function showLibrary(selected:Library) {
  const receiving=library.value?.id===selected.id
  const previous=receiving ? new Map(pages) : undefined
  const focus=active.value?.id
  const retained=sameRevision(library.value?.id,pages,selected)
  clearTimeout(outlineTimer)
  for (const [id,entry] of editors) {
    if (retained.has(id)) continue
    entry.destroy()
    editors.delete(id)
  }
  pages.clear()
  active.value=undefined
  if (!receiving) {
    sidebar.value=true
    outlineOpen.value=true
    knowledgeOpen.value=true
  }
  source.value=false
  headings.value=[]
  navigation++
  knowledge.value=mountedKnowledge.value=false
  selectedPoint.value=undefined
  previousPage.value=undefined
  desktopLibrary.value=selected.id
  points.value=useDesktopPoints(selected.id,changeSaved)
  // A receive replaces the dialogs' model without changing the library ID.
  pointSession.value++
  refreshPointModel()
  library.value=selected
  await tree.attach({library:selected.id,treeVersion:selected.treeVersion,notes:selected.pages})
  picking.value=false
  await nextTick()
  if (previous) {
    for (const [id,page] of previous) {
      if (retained.has(id)) pages.set(id,page)
      else if (byId.value.has(id)) await openNote(id,false)
    }
    if (focus && pages.has(focus)) return openNote(focus,false)
    if (pages.size) return openNote([...pages.keys()][0],false)
  }
  if (notes.value.length) await openNote(notes.value[0].id,false)
}

async function keepDrafts() {
  for (const page of dirty.value) {
    await page.flush()
    if (page.dirty && !page.draftSaved) throw new Error('草稿尚未保留，请返回原知识库手动保存。')
  }
}

async function finishVault(switching:boolean) {
  const timer=window.setTimeout(()=>uploadNotice.value?.showModal(),500)
  try {
    return await vault.finish(switching)
  } finally {
    window.clearTimeout(timer)
    uploadNotice.value?.close()
  }
}

async function switchLibrary() {
  if (switchBlocked.value) return
  switching.value=true
  try {
    await keepDrafts()
    picking.value=true
    const result=await finishVault(true)
    selectionError.value=result==='skipped'?'上次同步尚未核实，下次打开原库时将重新检查。':vault.remoteIssue.value
  } catch (cause) {
    warn(String(cause))
  } finally {
    switching.value=false
  }
}

async function choose(action:'open'|'create') {
  if (switchBlocked.value) return
  switching.value=true
  selectionError.value=''
  try {
    // While the picker is visible the old editor is hidden, not destroyed.
    // A failed or cancelled selection must leave its views and lock intact.
    await keepDrafts()
    const selected=await invoke<Library|null>('select_library',{action,current:library.value?.id ?? null})
    if (selected) {
      await showLibrary(selected)
      void vault.attach()
    }
  } catch (error) {
    selectionError.value=error instanceof Error ? error.message : String(error)
  } finally {
    switching.value=false
  }
}

async function removeTab(page:DocumentState) {
  const ids=[...pages.keys()]
  const index=ids.indexOf(page.id)
  if (previousPage.value?.id===page.id) previousPage.value=undefined
  editors.get(page.id)?.destroy()
  editors.delete(page.id)
  pages.delete(page.id)
  if (active.value!==page) return
  active.value=undefined
  headings.value=[]
  const next=ids[index+1] ?? ids[index-1]
  if (next) await openNote(next)
}

function askClose(page:DocumentState) {
  if (opening.value || page.writing || recovering.value || leaving.value) return
  if (!page.dirty && !page.recovery) return void removeTab(page)
  closingPage.value=page
  closing.value?.showModal()
}

async function finishClose(action:'save'|'keep'|'discard') {
  if (leaving.value || saving.value) return
  const target=closingPage.value
  if (action==='discard' && !target) return
  leaving.value=true
  try {
    for (const page of target ? [target] : dirty.value) {
      if (action==='keep') await page.flush()
      else if (action==='discard') await page.discard()
      else if (page.pending || page.recovery) return
      else {
        await page.save()
        if (page.impact) {
          closing.value?.close()
          await openNote(page.id)
          impact.value?.showModal()
          return
        }
      }
      if (page.dirty && (action!=='keep' || !page.draftSaved)) return
    }
    if (target) {
      closing.value?.close()
      await removeTab(target)
    } else {
      if (await finishVault(false)==='cancelled') {
        closing.value?.close()
        return warn('已取消退出，本机自动备份仍在进行。')
      }
      await getCurrentWindow().destroy()
    }
  } catch (error) {
    warn(String(error))
  } finally {
    leaving.value=false
  }
}

onMounted(async()=>{
  window.addEventListener('online',vault.online)
  window.addEventListener('keydown',keydown)
  window.addEventListener('pagehide',flushActiveDraft)
  window.addEventListener('pointerdown',dismissSelectionMenu)
  window.addEventListener('blur',dismissSelectionMenu)
  try {
    await getCurrentWindow().onCloseRequested(async event=>{
      const backingUp=vault.action.value==='autoBackup'
      if (switching.value || leaving.value || (waitingForVault.value && !backingUp) ||
          busy.value || points.value?.busy.value || managing.value || recovering.value || document.querySelector('dialog[open]')) {
        event.preventDefault()
        return
      }
      if (!dirty.value.length && !saving.value) {
        if (backingUp || (vault.status.value?.enabled && !unverified.value)) {
          event.preventDefault()
          await finishClose('keep')
        }
        return
      }
      event.preventDefault()
      closingPage.value=undefined
      if (!closing.value?.open) closing.value?.showModal()
    })
    const current=await invoke<Library|null>('current_library')
    if (current) {
      await showLibrary(current)
      void vault.attach()
    }
  } catch (error) {
    selectionError.value='桌面窗口初始化失败：'+String(error)
  } finally {
    switching.value=false
  }
})
onUnmounted(()=>{
  window.removeEventListener('online',vault.online)
  window.removeEventListener('keydown',keydown)
  window.removeEventListener('pagehide',flushActiveDraft)
  window.removeEventListener('pointerdown',dismissSelectionMenu)
  window.removeEventListener('blur',dismissSelectionMenu)
  vault.stop()
})
</script>

<template>
  <div class="workspace desktop" :class="{configuring:settingsOpen}">
    <LibraryPicker v-if="picking" :current="library?.name" :busy="switchBlocked" :error="selectionError"
      @recover="vaultDialog?.open($event)"
      @choose="choose" @back="picking=false; selectionError=''; editor?.view.focus()"/>
    <Knowledge ref="knowledgeView" v-if="library && mountedKnowledge && points" :key="'map-'+library.id" v-show="knowledge"
      :visible="knowledge" :model="points" :tree="tree" :selected="selectedPoint"
      :inert="locked || leaving" @select="selectedPoint=$event" @active="dialogManaging=$event"
      @read="(item,at)=>navigate({id:item.note,revision:item.revision},at ?? item.start)" @document="navigate"
      @back="knowledge=false; active && openNote(active.id)"/>
    <aside v-if="library" v-show="sidebar && !picking && !knowledge && !settingsOpen" :key="library.id" :inert="locked || leaving">
      <div class="brand">
        <img src="./cloud.svg" alt="">MyCloud
        <button class="icon" title="收起侧栏" aria-label="收起侧栏" @click="sidebar=false"><PanelLeftClose/></button>
      </div>
      <button class="entry quick" title="搜索和最近访问 (Ctrl+P)" aria-label="搜索与最近访问" :disabled="opening" @click="searchDialog?.open()">
        <Search/>搜索与最近访问<kbd>Ctrl P</kbd>
      </button>
      <button class="entry islands" :disabled="opening" @click="showKnowledge()">知识云图<ArrowUpRight/></button>
      <PageTree :notes="notes" :active="active?.id" :dirty="dirtyIds" :busy="treeBlocked"
        @organize="openOrganizer" @collect="id=>collectPoint(id,true)"
        @select="openNote" @refresh="tree.refresh" @reorder="tree.reorder" @move-to="tree.move"
        @create="parent=>pageDialog?.open({kind:'create',parent})"
        @rename="id=>pageDialog?.open({kind:'rename',id})"
        @move="id=>pageDialog?.open({kind:'move',id})"/>
      <template v-if="headings.length">
        <button class="side-label outline-toggle" :aria-expanded="outlineOpen" @click="outlineOpen=!outlineOpen">
          本篇大纲<ChevronDown v-if="outlineOpen"/><ChevronRight v-else/>
        </button>
        <div v-show="outlineOpen" class="outline">
          <button v-for="h in headings" :key="h.line" :style="{paddingLeft:(h.level*11)+'px'}"
            :class="{here:h.line===currentHeading}" :aria-current="h.line===currentHeading ? 'location' : undefined"
            :title="h.text" @click="editor?.jump(h.line)">{{ h.text }}</button>
        </div>
      </template>
      <template v-if="active">
        <button class="side-label outline-toggle" :aria-expanded="knowledgeOpen" @click="knowledgeOpen=!knowledgeOpen">
          本篇知识点<ChevronDown v-if="knowledgeOpen"/><ChevronRight v-else/>
        </button>
        <div v-show="knowledgeOpen" class="outline page-points">
          <span v-if="!pagePoints.length" class="no-points">暂无知识点</span>
          <button v-for="{id,name,range,hue} in pagePoints" :key="id"
            :class="{here:range && line>=range.first && line<=range.last}"
            :title="name" :disabled="!range || !!active.recovery" @click="range && editor?.jump(range.first)">
            <i :style="{backgroundColor:'hsl('+hue+' 54% 46%)'}"></i>
            <span>{{ name }}</span>
            <small>{{ !range ? '待定位' : range.first===range.last ? range.first : range.first+'–'+range.last }}</small>
          </button>
        </div>
      </template>
      <div class="mountains" aria-hidden="true"></div>
      <div class="shelf">
        <button class="entry" :disabled="treeBlocked" @click="organize?.open({mode:'trash'})"><Trash2/>回收站</button>
        <button class="entry settings" title="排版设置 (Ctrl+,)" aria-label="排版设置" :disabled="opening"
          @click="settingsOpen=true"><Settings/><span>排版设置</span></button>
      </div>
      <button class="device backup" aria-label="备份与同步" :title="vault.remoteIssue.value || vault.error.value || '备份与同步'"
        @click="vaultDialog?.open()">
        <Cloud/><span>备份与同步</span>
        <small :class="{issue:vault.conflict.value || vault.remoteIssue.value || vault.error.value}">{{ badge }}</small>
      </button>
      <button class="device" :disabled="switchBlocked" :title="library.name" @click="switchLibrary">
        <HardDrive/><span>{{ library.name }}</span>切换知识库
      </button>
    </aside>
    <main v-show="!picking && !knowledge" :inert="locked || leaving">
      <header>
        <button v-if="!sidebar" class="icon" title="展开侧栏" aria-label="展开侧栏" @click="sidebar=true"><PanelLeft/></button>
        <button v-if="previousPage" class="back" :title="previousPage.kind==='map'?'返回云图 (Alt+←)':'返回原稿 (Alt+←)'" @click="goBack">
          <ArrowLeft/>{{ previousPage.kind==='map'?'返回云图':'返回原稿' }}
        </button>
        <div ref="tabs" class="tabs" role="tablist" aria-label="已打开的页面">
          <div v-for="[id,page] in pages" :key="id" class="tab" :class="{chosen:id===active?.id}">
            <button role="tab" :aria-selected="id===active?.id" :title="tree.path(id).map(n=>n.title).join(' / ')"
              :aria-label="byId.get(id)?.title" @click="openNote(id)">
              <i v-if="page.dirty || page.recovery" title="未保存"></i><FileText v-else/>
              <span>{{ byId.get(id)?.title }}</span>
            </button>
            <button class="close-tab" :disabled="page.writing || opening || recovering"
              :aria-label="'关闭：'+byId.get(id)?.title" @click="askClose(page)"><X/></button>
          </div>
        </div>
        <button class="icon new-page" title="新建根页面 (Ctrl+N)" aria-label="新建页面" :disabled="treeBlocked"
          @click="pageDialog?.open({kind:'create',parent:null})"><Plus/></button>
        <div class="actions" v-if="active" :inert="waitingForTree">
          <div class="modes" :inert="!!active.recovery">
            <button :aria-pressed="!source" @click="source && toggleSource()">即时编辑</button>
            <button :aria-pressed="source" @click="!source && toggleSource()"><CodeXml/>源码</button>
          </div>
          <button class="save" title="保存到本机 (Ctrl+S)" :disabled="active.writing || !active.dirty || !!active.recovery"
            @click="saveCurrent()"><Save/>{{ active.writing?'处理中':active.pending?(active.retry?'重试原保存':'核对保存'):'保存' }}</button>
        </div>
      </header>
      <div v-if="warning || pending" role="alert" class="notice">
        <span>{{ warning || (busy?'正在核对页面变更…':'页面变更结果待核。') }}</span>
        <button v-if="pending" :disabled="busy" @click="reconcileTree">{{ retry?'重试原操作':'核对变更' }}</button>
      </div>
      <div v-if="points?.pending.value && !points.busy.value" role="alert" class="notice">
        <span>知识点变更待核对，已保留原请求。请勿重复提交。</span>
        <button :disabled="opening" @click="showKnowledge()">前往云图核对</button>
      </div>
      <div v-if="vault.incoming.value && !deferred" class="notice incoming" role="status">
        <span>云端有变更，确认前不会覆盖本机内容。</span>
        <button @click="vaultDialog?.open()">{{ vault.review.value?'查看差异':'重新核对' }}</button>
        <button @click="deferred=true">稍后处理</button>
      </div>
      <div class="writing" :inert="waitingForTree"
        @keydown="reading=true" @pointerdown="reading=true" @wheel.passive="reading=true">
        <EditorTools v-if="active" :inert="!!active.recovery" :tree-blocked="treeBlocked" :has-selection="hasSelection"
          @run="editor?.run($event)" @image="imageInput?.click()" @reference="pickLink()" @collect="collectPoint()" @cite="pickCitation()"
          @child="pageDialog?.open({kind:'create',parent:active.id,link:true})"
          @copy="copyReference" @backlinks="showBacklinks"/>
        <input ref="imageInput" type="file" hidden accept="image/png,image/jpeg,image/gif,image/webp" @change="insertImage">
        <div v-if="failure || active?.error" role="alert" class="notice">{{ failure || active?.error }}</div>
        <div class="paper">
          <div ref="host" class="editors" :style="editorStyle" :class="{replacing}" :inert="!!active?.recovery"
            @contextmenu="openSelectionMenu"></div>
          <button class="replace-toggle" :aria-expanded="replacing" :disabled="!!active?.recovery"
            :aria-label="replacing?'收起替换':'展开替换'" :title="replacing?'收起替换':'展开替换'" @click="toggleReplace">
            <ChevronDown v-if="replacing"/><ChevronRight v-else/>
          </button>
          <div v-if="!active && !opening" class="empty">
            <button class="primary" :disabled="treeBlocked" @click="pageDialog?.open({kind:'create',parent:null})"><Plus/>{{ notes.length ? '新建根页面' : '新建第一个页面' }}</button>
            <button v-if="notes.length" @click="sidebar=true">从侧栏打开已有笔记</button>
          </div>
          <div v-if="active?.recovery" class="restore">
            <div class="card">
              <h2>{{ active.reviewTrace ? '正文相同，编辑轨迹无法恢复' : '发现上次未保存的草稿' }}</h2>
              <p v-if="active.reviewTrace">草稿可能移动过知识点的位置。稍后核对会关闭标签并保留草稿；丢弃轨迹会删除草稿，保留已保存的正文和知识点位置。</p>
              <p v-else-if="active.pending">上次保存待核。恢复输入后可继续核对，不会自动提交。</p>
              <p v-else>{{ active.recovery.revision===active.revision ? '恢复后仍需手动保存。' : '正文修订已变化。请先对照，恢复仅替换编辑区。' }}</p>
              <div class="drafts">
                <section v-if="active.recovery.revision!==active.revision">
                  <strong>本机正文 · 修订 {{ active.revision }}</strong>
                  <pre>{{ active.text }}</pre>
                </section>
                <section>
                  <strong>本机草稿 · 基于修订 {{ active.recovery.revision }}</strong>
                  <pre>{{ active.recovery.text }}</pre>
                </section>
              </div>
              <div class="row" :inert="recovering">
                <button v-if="active.reviewTrace" class="primary" :disabled="opening" @click="removeTab(active)">稍后核对</button>
                <button :disabled="active.pending" @click="recover(false)">{{ active.reviewTrace ? '保留正文，丢弃轨迹' : '丢弃草稿' }}</button>
                <button v-if="!active.reviewTrace" class="primary" @click="recover(true)">{{ active.recovery.revision===active.revision?'恢复草稿':'采用草稿替换编辑区' }}</button>
              </div>
            </div>
          </div>
        </div>
        <details v-if="children.length" ref="childList" class="child-pages">
          <summary>子页面 · {{ children.length }}</summary>
          <div><button v-for="child in children" :key="child.id" @click="openNote(child.id)"><FileText/>{{ child.title }}</button></div>
        </details>
        <footer v-if="active">
          <div class="status" :class="{draft:active.dirty || active.recovery}">
            <i v-if="active.dirty || active.recovery"></i><Check v-else/>
            {{ active.writing?'正在保存':active.pending?'保存结果待核':active.recovery?'等待核对草稿':active.dirty?(active.draftSaved?'草稿已保留 · 未正式保存':'未保存'):'已保存到本机' }}
          </div>
          <span class="stat">第 {{ line }} 行 / 共 {{ lines }} 行 · 修订 {{ active.revision }}</span>
          <button v-if="badge" class="sync" :class="{issue:vault.conflict.value || vault.remoteIssue.value || vault.error.value}"
            aria-label="查看整库同步状态" :title="vault.remoteIssue.value || vault.error.value || '仅同步已保存的内容'"
            @click="vaultDialog?.open()"><Cloud/>整库 · {{ badge }}</button>
        </footer>
      </div>
    </main>
    <PageDialog ref="pageDialog" :tree="tree" @active="dialogManaging=$event" @created="created"/>
    <SearchDialog v-if="library" :key="'search-'+library.id" ref="searchDialog" :tree="tree" @active="dialogManaging=$event"
      @pick="navigate" @point="showKnowledge"/>
    <ReferenceDialog ref="reference" :tree="tree" @active="dialogManaging=$event"
      @registered="vault.committed()" @repaired="repaired" @copied="warn('已复制引用')"/>
    <CitationDialog v-if="library && points" :key="'citation-'+pointSession" ref="citation" :model="points" @active="dialogManaging=$event"/>
    <PointDialog v-if="library && points" :key="'point-'+pointSession" ref="pointDialog" :model="points"
      @active="pointEditing=$event" @saved="pointSaved" @bind="bindEvidence"/>
    <div v-if="selectionMenu" class="selection-menu" role="menu" aria-label="选区操作"
      :style="{left:selectionMenu.x+'px',top:selectionMenu.y+'px'}" @pointerdown.stop>
      <button role="menuitem" @click="collectPoint()"><Network/>收为知识点</button>
      <button role="menuitem" @click="collectPoint(undefined,true)"><FileText/>将整页收为知识点</button>
      <button role="menuitem" @click="copyReference()"><Copy/>复制引用</button>
      <button role="menuitem" @click="copySelectedText()"><Copy/>复制文字</button>
    </div>
    <VaultDialog ref="vaultDialog" :vault="vault" :name="library?.name" @later="deferred=true"/>
    <dialog ref="uploadNotice" aria-labelledby="wait-title" @cancel.prevent="vault.skipWait">
      <div v-if="vault.action.value==='autoBackup'" class="card">
        <h2 id="wait-title">正在完成本机自动备份…</h2>
        <p>备份结束后继续退出。等待超过 15 秒将取消退出，不中断备份。</p>
        <div class="row"><button @click="vault.skipWait">取消退出</button></div>
      </div>
      <div v-else class="card">
        <h2 id="wait-title">正在核对云端同步…</h2>
        <p>最多等待 15 秒。提前离开不代表上传成功或取消，下次打开此库时会重新核对。</p>
        <div class="row"><button @click="vault.skipWait">{{ switching?'直接切换':'直接退出' }}</button></div>
      </div>
    </dialog>
    <TypographyDialog v-if="settingsOpen" v-model="typography" :source="source"
      :paper="!active?.recovery ? editor?.view.contentDOM : undefined" @close="closeSettings"/>
    <div v-if="unverified" class="restore">
      <div class="card" role="alert">
        <h2>需要核实当前知识库</h2>
        <p>{{ vault.error.value }}</p>
        <button class="primary" :disabled="!!running" @click="vault.recheck">重新核对知识库</button>
      </div>
    </div>
    <dialog ref="confirmation" aria-label="确认引用操作">
      <div class="card">
        <h2>确认引用操作</h2>
        <p>{{ promptText }}</p>
        <div class="row">
          <button autofocus @click="confirmation?.close()">取消</button>
          <button class="primary" @click="confirmation?.close('yes')">确认</button>
        </div>
      </div>
    </dialog>
    <OrganizeDialog ref="organize" :tree="tree" :unsafe="unsafe" @active="dialogManaging=$event" @completed="organized"/>
    <dialog ref="links" aria-label="反向链接">
      <div class="card">
        <button class="icon close" aria-label="关闭反向链接" @click="links?.close()"><X/></button>
        <h2>反向链接</h2>
        <p v-if="!backlinks.length">还没有已保存的页面引用这里。</p>
        <div class="link-list">
          <button v-for="(item,index) in backlinks" :key="index" @click="followBacklink(item)">
            <span>{{ item.title }}</span><small>{{ sourceLabel(item) }}</small>
          </button>
        </div>
      </div>
    </dialog>
    <dialog ref="impact" aria-label="保存会影响现有引用">
      <div class="card">
        <h2>保存会影响现有引用</h2>
        <p>以下 {{ active?.impact?.items.length }} 处引用或知识点依据将失效或需要重新定位。取消会保留草稿。</p>
        <div class="link-list">
          <div v-for="(item,index) in active?.impact?.items" :key="index">
            <span>{{ item.title }}</span><small>{{ sourceLabel(item) }}</small>
          </div>
        </div>
        <div class="row">
          <button @click="impact?.close()">取消</button>
          <button class="danger" @click="saveCurrent(true)">确认影响并保存</button>
        </div>
      </div>
    </dialog>
    <div v-if="message" class="toast" role="status">{{ message }}</div>
    <dialog ref="closing" @cancel="leaving && $event.preventDefault()" @close="closingPage=undefined">
      <div class="card">
        <h2>{{ saving ? '正在保存…' : closingPage ? '关闭此标签页？' : '关闭 MyCloud？' }}</h2>
        <p v-for="page in closingPage?[closingPage]:dirty" :key="page.id">
          {{ byId.get(page.id)?.title }} · {{ page.error || (page.pending?'保存结果待核':'有未保存内容') }}
        </p>
        <div class="row">
          <button :disabled="leaving" @click="closing?.close()">取消</button>
          <button v-if="closingPage" class="danger" :disabled="saving || leaving || closingPage.pending"
            @click="finishClose('discard')">放弃修改</button>
          <button :disabled="saving || leaving" @click="finishClose('keep')">{{ closingPage?'保留草稿':'保留草稿退出' }}</button>
          <button class="primary" :disabled="saving || leaving || (closingPage ? closingPage.pending || !!closingPage.recovery : unresolved)"
            @click="finishClose('save')">{{ closingPage?'保存并关闭':'保存并退出' }}</button>
        </div>
      </div>
    </dialog>
  </div>
</template>

<style scoped>
.notice.incoming { background:var(--mc-side); color:var(--mc-ink) }
.notice.incoming button { color:var(--mc-accent); background:var(--mc-selected) }
.desktop { background:var(--mc-paper); color:var(--ink); --settings-width:clamp(300px,26vw,348px) }
.desktop.configuring { padding-left:var(--settings-width) }
.desktop aside {
  position:static; width:clamp(220px,19.2vw,264px);
  padding-bottom:7px; font-size:13px; overflow-y:auto;
}
.brand { height:64px; padding:0 3px; margin:0; gap:8px }
.brand img { width:33px; height:33px }
.brand button { margin-left:auto }
.entry { flex:none; justify-content:flex-start; color:var(--muted); height:34px; gap:8px }
.quick { background:var(--mc-paper); border:1px solid var(--line) }
.entry kbd { margin-left:auto; font-size:11px }
button.islands {
  justify-content:flex-start; align-items:flex-start; gap:4px; padding:10px 12px;
  height:clamp(54px,8.5vh,78px); color:var(--accent); font-weight:600; font-size:14px;
  border-radius:10px; margin:10px 0 7px;
  background:var(--pale) url('./islands.svg') right center / cover no-repeat;
}
.islands svg { width:15px; margin-top:1px }
button.islands:not(:disabled):hover { background-color:#cbe7dc; color:#0d584f; box-shadow:inset 0 0 0 1px #a3cfc1 }
.desktop aside :deep(.tree-heading),.outline-toggle {
  font-size:12px; font-weight:600; height:31px; padding-left:7px; margin:2px 0;
}
.desktop aside :deep(nav) { flex:0 1 auto; min-height:65px; max-height:none; margin:0 }
.desktop aside:has(.outline-toggle[aria-expanded=true]) :deep(nav) { max-height:40vh }
.desktop aside :deep(.node) { height:32px; color:var(--ink) }
.desktop aside :deep(.node.current),.tab.chosen,.entry[aria-pressed=true] {
  background:var(--pale); color:var(--accent); font-weight:600;
}
.desktop aside :deep(.node:not(.current):is(:hover,.opened)) { background:#e3ede7 }
.desktop aside :deep(.page-link svg) { width:15px; color:var(--muted) }
.outline-toggle { justify-content:space-between; margin-top:7px }
.outline { flex:0 1 auto; min-height:29px; max-height:22vh; margin:0 2px 0 10px }
.outline button { color:var(--muted); border-color:var(--line); height:27px; font-size:12px }
.outline button.here { color:var(--accent); border-color:var(--accent) }
.page-points button { display:flex; align-items:center; gap:7px; padding:0 7px 0 10px }
.page-points button i { flex:none; width:8px; height:8px; border-radius:50%; opacity:.8 }
.page-points button span { color:inherit; white-space:nowrap; overflow:hidden; text-overflow:ellipsis }
.page-points small { margin-left:auto; font-size:11px; font-variant-numeric:tabular-nums }
.no-points { display:block; padding:5px 10px }
.mountains {
  flex:1 3 114px; min-height:62px; max-height:155px;
  margin:auto -14px 0; pointer-events:none;
  background:url('./mountains.svg') center 25% / cover no-repeat;
  mask-image:linear-gradient(transparent,#000 11%,#000 75%,transparent);
}
.shelf { display:flex; flex:none }
.shelf button { padding:0 8px; gap:5px; font-size:13px }
.shelf .settings { margin-left:auto }
.device { justify-content:flex-start; gap:8px; color:var(--muted); flex:none; padding-inline:8px; height:32px }
.device span { text-align:left; overflow:hidden; text-overflow:ellipsis; flex:1 }
.device small { color:var(--accent); font-size:12px }
.device .issue,.sync.issue,.status.draft { color:#915121 }
.device svg,.shelf svg { width:16px }
@media (max-height:680px) {
  .brand { height:48px }
  .brand img { width:28px; height:28px }
  button.islands { height:41px; margin:6px 0 2px; background-size:auto 60px }
  .outline-toggle { margin-top:3px }
  .mountains { min-height:0; flex-basis:64px }
  .shelf button,.device { height:29px }
}
@media (max-height:560px) {
  .mountains { background:none; flex-basis:0 }
}
header { height:49px; padding:0 14px; gap:8px }
header .back { flex:none; font-size:13px; padding-inline:6px; color:var(--accent) }
.tab { max-width:100%; color:var(--muted) }
.tab [role=tab] { min-width:0; height:31px }
.tab.chosen .close-tab:hover { background:#c7e6de }
.new-page { margin:0 }
.empty .primary { color:white; justify-self:center }
.actions { flex:none; gap:10px }
.modes { background:var(--sidebar); padding:2px }
.modes button { color:var(--muted) }
.modes [aria-pressed=true] { color:var(--accent); background:var(--mc-paper) }
button.save { height:31px; min-width:78px; font-size:13px; padding-inline:10px }
button.save:disabled { background:var(--sidebar); color:var(--muted); opacity:1 }
.writing { flex:1; min-height:0; display:flex; flex-direction:column; container-type:inline-size }
.replace-toggle { display:none; position:absolute; top:5px; left:4px; width:26px; height:26px; padding:0; color:var(--accent) }
.editors:has(> .cm-editor:not([hidden]) .cm-search) + .replace-toggle { display:flex }
.child-pages { flex:none; padding:1px 14px }
.child-pages summary { cursor:pointer; padding:5px 6px }
footer { height:33px; color:var(--muted); padding:0 16px; gap:14px; white-space:nowrap }
.status { color:var(--accent) }
.stat { min-width:0; overflow:hidden; text-overflow:ellipsis }
.sync { height:28px; padding-inline:5px; flex:none }
.sync svg { width:15px }
.restore { padding:12px; place-items:center; grid-template: minmax(0,1fr) / minmax(0,1fr) }
.restore .card { max-height:100%; min-width:0; width:min(520px,100%); display:flex; flex-direction:column }
.restore .card:has(section + section) { max-width:none; width:min(950px,100%) }
.restore .card h2 { margin-bottom:9px }
.drafts { display:flex; gap:14px; min-height:0; overflow:auto }
.drafts section { flex:1; min-width:0; display:flex; flex-direction:column }
.drafts strong { font-size:13px; color:var(--accent) }
.drafts pre { margin:6px 0 0; max-height:44vh; flex:1 1 auto }
@container (max-width:755px) {
  .drafts { flex-direction:column }
  .drafts section { min-height:86px }
  .drafts pre { max-height:23vh }
  .restore .card { padding:15px 18px }
  .restore .row { margin-top:10px }
}
.link-list { margin-top:10px }
.link-list button { text-align:left }
.selection-menu {
  position:fixed; z-index:40; display:grid; min-width:164px; padding:5px;
  background:var(--mc-paper,white); border:1px solid var(--line); border-radius:9px;
  box-shadow:0 8px 24px rgba(24,52,46,0.16);
}
.selection-menu button { justify-content:flex-start; gap:8px; height:32px; font-size:13px; color:var(--ink) }
.selection-menu button:first-child { color:var(--accent); font-weight:600 }
.selection-menu button svg { width:15px; height:15px }
.toast { z-index:3 }
</style>
