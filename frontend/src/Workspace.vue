<script setup lang="ts">
import { computed, nextTick, onActivated, onDeactivated, onMounted, onUnmounted, ref, shallowReactive, shallowRef, watch } from 'vue'
import type { EditorView } from '@codemirror/view'
import {
  AlignLeft, ArrowLeft, Bold, BookCopy, ChevronDown, ChevronRight, CircleAlert, CircleCheck, CodeXml,
  Download, FilePlus2, FileText, LogOut, Plus, Heading1, Heading2, ImagePlus,
  Italic, Keyboard, Link2, List, Maximize2, Minimize2, Network, Notebook, PanelLeft,
  Redo2, Save, Search, Files, Sigma, SquareCode, Table2, TextQuote, Trash2, Undo2, X,
} from '@lucide/vue'
import { createEditor, outline, pageLink, type Heading, type Tool } from './editor'
import { openSession, type Backlink, type Session } from './session'
import { refreshEmbeds } from './live'
import ReferenceDialog from './ReferenceDialog.vue'
import Knowledge from './Knowledge.vue'
import { usePoints, type Binding } from './points'
import PageTree from './PageTree.vue'
import PageDialog from './PageDialog.vue'
import OrganizeDialog from './OrganizeDialog.vue'
import SearchDialog from './SearchDialog.vue'
import { clearHighlight, locate, type Destination } from './searchNavigation'
import { useVisits } from './visits'
import { usePageTree, type Change } from './tree'
import { account, authorized, logout } from './access'
import 'katex/dist/katex.min.css'

type Action = Tool|'image'|'child'|'pageLink'|'copyLink'
type Editor = ReturnType<typeof createEditor>
const tools: {id:Action, name:string, icon:typeof Bold, start?:boolean}[] = [
  {id:'undo',name:'撤销  Ctrl+Z',icon:Undo2},
  {id:'redo',name:'重做  Ctrl+Shift+Z',icon:Redo2},
  {id:'h1',name:'一级标题',icon:Heading1,start:true},
  {id:'h2',name:'二级标题',icon:Heading2},
  {id:'bold',name:'粗体  Ctrl+B',icon:Bold},
  {id:'italic',name:'斜体  Ctrl+I',icon:Italic},
  {id:'code',name:'行内代码',icon:CodeXml},
  {id:'quote',name:'引用',icon:TextQuote,start:true},
  {id:'list',name:'列表',icon:List},
  {id:'link',name:'链接',icon:Link2,start:true},
  {id:'pageLink',name:'插入引用',icon:Files},
  {id:'copyLink',name:'复制引用',icon:BookCopy},
  {id:'child',name:'新建子页面并插入链接',icon:FilePlus2},
  {id:'image',name:'插入图片',icon:ImagePlus},
  {id:'table',name:'表格',icon:Table2},
  {id:'math',name:'数学公式',icon:Sigma},
  {id:'block',name:'代码块',icon:SquareCode},
  {id:'find',name:'查找  Ctrl+F',icon:Search,start:true},
]
const tree = usePageTree()
const graph = usePoints()
const knowledge = ref<InstanceType<typeof Knowledge>>()
const cloud = ref(false)
const openedMap = ref(false)
const selectedPoint = ref<string>()
const lastView = 'mycloud:view:'+JSON.stringify([account.value!.library,account.value!.username])
function preferMap() {
  try { return localStorage.getItem(lastView)!=='notes' }
  catch { return true }
}
function rememberView() {
  try { localStorage.setItem(lastView,cloud.value ? 'map' : 'notes') }
  catch { /* The URL still identifies the current view. */ }
}
const {notes, byId, busy, pending, warning, retry} = tree
const pageDialog = ref<InstanceType<typeof PageDialog>>()
const organizer = ref<InstanceType<typeof OrganizeDialog>>()
const searchDialog = ref<InstanceType<typeof SearchDialog>>()
const searching = ref(false)
const managing = ref(false)
const confirming = ref(false)
const referenceDialog = ref<InstanceType<typeof ReferenceDialog>>()
const tabs = ref<HTMLElement>()
const childList = ref(false)
const sessions = shallowReactive(new Map<string,Session>())
const editors = new Map<string,Editor>()
const current = shallowRef<Session>()
const source = ref(false)
const hidden = ref(window.innerWidth < 850)
const focusMode = ref(false)
const outlineOpen = ref(true)
const container = ref<HTMLElement>()
const picker = ref<HTMLInputElement>()
const modal = ref<HTMLDialogElement>()
const dialog = ref<'shortcuts'|'discard'|'compare'|'close'|'impact'|'links'>('shortcuts')
const closing = shallowRef<Session>()
const closingBusy = ref(false)
const closeError = ref('')
const error = ref('')
const waiting = ref('')
const feedback = ref('')
const headings = shallowRef<Heading[]>([])
const outlinePane = ref<HTMLElement>()
const line = ref(1)
const column = ref(1)
const topLine = ref(1)
const tabTitle = (id:string) => byId.value.get(id)?.title ?? '已移入回收站'
const title = computed(() => current.value ? tabTitle(current.value.id) : '我的笔记')
const removed = computed(()=>!!current.value && !byId.value.has(current.value.id))
const awaitingChange = computed(()=>{
  const change = pending.value?.command
  return (change?.action==='extract' || change?.action==='delete') && change.id===current.value?.id
})
const readOnly = computed(()=>removed.value || awaitingChange.value)
const ancestors = computed(() => tree.path(current.value?.id || null).slice(0,-1))
const children = computed(() => notes.value.filter(n=>n.parent===current.value?.id))
const dirtyIds = computed(() => new Set([...sessions.values()].filter(s=>s.status!=='clean').map(s=>s.id)))
const windowTitle = computed(()=>(cloud.value?'知识云图':title.value)+' · MyCloud')
watch(windowTitle,value=>{ if (account.value) document.title=value })
watch(current, async () => {
  childList.value = false
  await nextTick()
  tabs.value?.querySelector('.chosen')?.scrollIntoView({block:'nearest',inline:'nearest'})
})
const activeHeading = computed(() => headings.value.filter(h=>h.line <= topLine.value).at(-1))
watch(activeHeading, () => {
  const pane = outlinePane.value
  const active = pane?.querySelector<HTMLElement>('.here')
  if (!pane || !active) return
  const bounds = pane.getBoundingClientRect()
  const {top,bottom} = active.getBoundingClientRect()
  if (top < bounds.top) pane.scrollTop += top - bounds.top
  else if (bottom > bounds.bottom) pane.scrollTop += bottom - bounds.bottom
}, {flush:'post'})
const label = computed(() => {
  const s=current.value
  if (!s) return ''
  return { clean:'已保存', dirty:s.draftSaved ? '未保存 · 本机草稿已更新' : '未保存',
    saving:'保存中…', unknown:'保存结果待核', conflict:'版本冲突', recovery:'有本机草稿' }[s.status]
})
const editor = () => current.value ? editors.get(current.value.id) : undefined
const lookup = shallowRef<{ origin?:Session; message:string; restore?:()=>void }>()
const leaving = ref(false)
useVisits(() => {
  if (!account.value || cloud.value || readOnly.value || searching.value || managing.value || confirming.value || leaving.value
      || current.value?.status === 'recovery') return
  return current.value?.id
})
let timer: number | undefined
let outlineTimer: number | undefined
function warn(text: string) {
  feedback.value = text
  window.clearTimeout(timer)
  timer = window.setTimeout(()=>{feedback.value=''},4200)
}

function update(view:EditorView, docChanged:boolean) {
  if (view !== editor()?.view) return
  const at = view.state.selection.main.head
  const pos = view.state.doc.lineAt(at)
  line.value = pos.number
  column.value = at - pos.from + 1
  if (docChanged) {
    lookup.value = undefined
    window.clearTimeout(outlineTimer)
    outlineTimer = window.setTimeout(() => {headings.value = outline(current.value!.text)},220)
  }
}

function markPosition(view: EditorView) {
  if (view !== editor()?.view) return
  const offset = Math.max(0, view.scrollDOM.scrollTop - view.documentPadding.top + 35)
  topLine.value = view.state.doc.lineAt(view.lineBlockAtHeight(offset).from).number
}

function show(s: Session, reset = false) {
  const old = editor()
  if (old) {
    clearHighlight(old.view)
    old.view.dom.hidden = true
  }
  if (reset) {
    editors.get(s.id)?.destroy()
    editors.delete(s.id)
  }
  current.value = s
  let entry = editors.get(s.id)
  const reused = !!entry
  if (!entry) {
    entry = createEditor(container.value!, s, source.value, update, warn, openReference, repair, ()=>pickReference(true))
    editors.set(s.id, entry)
    const view = entry.view
    view.scrollDOM.addEventListener('scroll', () => markPosition(view),{passive:true})
  }
  const view = entry.view
  view.dom.hidden = false
  if (reused) refreshEmbeds(view)
  if (view.dom.classList.contains('raw') !== source.value) entry.setSource(source.value)
  window.clearTimeout(outlineTimer)
  headings.value=outline(s.text)
  update(view,false)
  view.requestMeasure()
  requestAnimationFrame(()=>markPosition(view))
}

// A slow open must not move focus back after a later selection.
let navigation = 0
const opening = new Map<string,Promise<Session>>()
function inDialog() {
  return !!document.querySelector('dialog[open]')
}
async function select(id:string, replace=false, hit?:Destination) {
  if (inDialog() || !account.value) return
  const ticket = ++navigation
  if (window.innerWidth < 850) hidden.value = true
  waiting.value = id
  error.value = ''
  try {
    if (!byId.value.has(id) && !sessions.has(id)) await tree.refresh()
    if (!byId.value.has(id) && !sessions.has(id)) throw new Error('找不到链接指向的页面，可能已移入回收站。')
    if (ticket !== navigation) return
    const old = current.value
    if (old?.id !== id) {
      void old?.flush()
      let session = sessions.get(id)
      if (!session) {
        const load = opening.get(id) || openSession(id, published)
        opening.set(id,load)
        try { session = await load }
        finally { opening.delete(id) }
        if (ticket !== navigation || !account.value || inDialog()) {
          if (waiting.value !== id || !account.value || inDialog()) session.dispose()
          return
        }
        sessions.set(id,session)
      }
      show(session)
      if (!replace && session.status !== 'recovery') editor()?.view.focus()
    }
    if (old === current.value) dismissLookup()
    else lookup.value = undefined
    const view = editor()?.view
    if (hit && view && current.value && current.value.status !== 'recovery') {
      const samePage = old === current.value
      const { doc, selection } = view.state
      const snapshot = view.scrollSnapshot()
      const message = locate(view,current.value,hit)
      if (!samePage || message) {
        lookup.value = {
          origin:old, message,
          restore:samePage && old.status==='clean' && hit.revision===old.revision ? () => {
            if (view.state.doc === doc) view.dispatch({selection, effects:snapshot})
            view.focus()
          } : undefined,
        }
      }
    }
    rememberView()
    const hash = '#' + id
    if (replace) window.history.replaceState(null,'',hash)
    else if (location.hash !== hash) window.history.pushState(null,'',hash)
  } catch(e) {
    if (ticket !== navigation) return
    const msg = e instanceof Error && e.name==='Error' ? e.message : '无法打开页面，请检查网络。'
    if (current.value) warn(msg)
    else error.value = msg
  } finally {
    if (ticket === navigation) waiting.value = ''
  }
}
function dismissLookup() {
  const entry = editor()
  if (entry) clearHighlight(entry.view)
  lookup.value = undefined
}
function backToReading() {
  const trail = lookup.value
  dismissLookup()
  if (trail?.restore) trail.restore()
  else if (trail?.origin) void select(trail.origin.id)
}
function pointHash() { return '#map/'+(selectedPoint.value || '') }

function showCloud(id=selectedPoint.value, replace=false) {
  if (!account.value || inDialog()) return
  navigation++
  waiting.value=''
  void current.value?.flush()
  openedMap.value = cloud.value = true
  selectedPoint.value=id || undefined
  rememberView()
  if (replace) window.history.replaceState(null,'',pointHash())
  else if (location.hash!==pointHash()) window.history.pushState(null,'',pointHash())
}

function choosePoint(id?:string) {
  selectedPoint.value=id
  if (cloud.value) window.history.replaceState(null,'',pointHash())
}

async function showNotes(binding?:Binding, destination?:string, replace=false, hit?:Destination) {
  cloud.value = false
  rememberView()
  await nextTick()
  if (cloud.value || !account.value) return
  if (binding) await openLine(binding.note,binding.revision,binding.start)
  else {
    const id = destination || current.value?.id || notes.value[0]?.id
    if (id) await select(id,replace,hit)
    else window.history.replaceState(null,'','/')
  }
  editor()?.view.requestMeasure()
  refreshVisible()
}

function historyChanged(){
  if (!account.value) return
  if (inDialog()) {
    window.history.replaceState(null,'',cloud.value ? pointHash() : current.value ? '#'+current.value.id : '/')
    return
  }
  const id = location.hash.slice(1)
  if (id.startsWith('map/')) showCloud(id.slice(4),true)
  else if (cloud.value) void showNotes(undefined,id,true)
  else if (id) void select(id,true)
}
async function start(){
  try {
    await tree.refresh()
    const id = location.hash.slice(1)
    error.value = ''
    if (id.startsWith('map/') || (!id && notes.value.length && !pending.value && preferMap())) {
      showCloud(id.slice(4),true)
    } else if (notes.value.length) await select(byId.value.has(id) ? id : notes.value[0].id,true)
    else window.history.replaceState(null,'','/')
  } catch { error.value = '无法打开工作区，请检查服务或网络。' }
}
async function refreshTree() {
  try {
    await tree.refresh()
    if (!pending.value) warning.value = ''
    warn('页面树已刷新')
  } catch { warn('无法刷新页面树，请检查网络。') }
}
async function reorder(id:string, direction:-1|1) {
  const parent = byId.value.get(id)!.parent
  const siblings = notes.value.filter(n=>n.parent===parent)
  const index = siblings.findIndex(n=>n.id===id)
  if (!siblings[index + direction]) return
  const before = siblings[direction < 0 ? index - 1 : index + 2]?.id || null
  try { await tree.submit({action:'move',id,parent,before}) }
  catch(e) { warn(e instanceof Error ? e.message : '移动失败，请刷新页面树。') }
}
async function checkTree() {
  try {
    const result = await tree.submit()
    if (!result) return
    if (['delete','restore','extract'].includes(result.command.action)) {
      await organized(result.command,result.id)
    } else if (result.command.action === 'create') {
      await select(result.id)
      warn('已确认新页面。如需正文链接，请在原页使用「插入引用」。')
    } else warn('已确认页面树变更')
  } catch(e) { warn(e instanceof Error ? e.message : '请刷新后核对页面树。') }
}
const updates = new BroadcastChannel('mycloud-references')
function refreshVisible() {
  const active = editor()
  if (active && !cloud.value && account.value && !document.hidden) refreshEmbeds(active.view)
}
updates.onmessage = event => {
  if (event.data==='tree' && account.value) void tree.refresh().catch(()=>warn('页面树已变化，请重新核对。'))
  refreshVisible()
}
function published() {
  if (!account.value) return
  refreshVisible()
  updates.postMessage('refresh')
}

// A source picker may outlive a login or a change in the original editor.
function pickReference(trigger=false) {
  const original = editor()
  if (!original || inDialog() || !account.value) return
  const {doc, selection} = original.view.state
  const accept = (markdown:string,embed:boolean) => {
    const now = original.view.state
    if (!account.value || editor()!==original || doc!==now.doc || !now.selection.eq(selection)) {
      warn('编辑位置已变，请重新插入。')
      return
    }
    original.insertLink(markdown,embed,trigger)
  }
  void referenceDialog.value?.open({mode:'insert',accept})
}
function copyReference() {
  const s = current.value, active = editor()
  if (!active || !s) return
  if (s.status!=='clean') return warn('请先保存来源页，再复制引用。')
  const {doc,selection} = active.view.state
  const {from,to} = selection.main
  const start = doc.lineAt(from).number-1
  const end = doc.lineAt(to>from ? to-1 : to).number
  void referenceDialog.value?.open({mode:'copy',id:s.id,revision:s.revision,start,end})
}
function repair(id:string,anchor:string) {
  if (!account.value || inDialog()) return
  void referenceDialog.value?.open({mode:'repair',id,anchor})
}
async function openReference(id:string, anchor?:string) {
  if (sessions.has(id) && !byId.value.has(id)) return warn('来源页不在页面树中，请先核对回收站。')
  if (!anchor) return select(id)
  const ticket = ++navigation
  try {
    const response = await authorized('/api/references/'+id+'?anchor='+encodeURIComponent(anchor))
    const data = await response.json()
    if (ticket!==navigation || !account.value || inDialog()) return
    if (!response.ok || data.library!==account.value.library || data.id!==id || data.anchor!==anchor) throw new Error()
    if (data.state==='missing' || data.state==='unresolved') {
      if (window.confirm('此引用已失效或需要重新定位。要为共用这个入口的页面重新选择来源范围吗？')) repair(id,anchor)
      return
    }
    await openLine(id,data.revision,data.start)
  } catch { if (ticket===navigation) warn('无法核实引用来源，原页保持不变。') }
}
async function openLine(id:string, revision:number, start:number) {
  modal.value?.close()
  const selected = select(id)
  const ticket = navigation
  await selected
  if (ticket!==navigation || current.value?.id!==id) return
  if (current.value.revision!==revision || current.value.status!=='clean' || !Number.isSafeInteger(start)) {
    warn('当前内容与引用版本不同，已保留原位置。')
    return
  }
  jump(start+1)
}
const backlinks = shallowRef<Backlink[]>([])
const linkStatus = ref('')
async function showBacklinks() {
  const s = current.value
  if (!s) return
  backlinks.value = []
  linkStatus.value = '正在核对已保存的页面…'
  display('links')
  try {
    const response = await authorized('/api/notes/'+s.id+'/backlinks')
    const data = await response.json()
    if (s!==current.value || !account.value) return
    if (!response.ok || data.library!==account.value.library) throw new Error()
    backlinks.value = data.items
    linkStatus.value = data.items.length ? '' : '暂时没有已保存的页面引用这里。'
  } catch { linkStatus.value = '未能完整核对反链，请稍后再试。' }
}
async function created(id:string, link:boolean) {
  if (link && byId.value.get(id)?.parent === current.value?.id) {
    editor()?.insertLink(pageLink(id,byId.value.get(id)!.title))
    await current.value?.flush()
  }
  await select(id)
}

function releaseTab(s:Session) {
  if (current.value===s) {
    window.clearTimeout(outlineTimer)
    current.value = undefined
    headings.value = []
  }
  sessions.delete(s.id)
  if (!current.value || lookup.value?.origin===s) lookup.value = undefined
  editors.get(s.id)?.destroy()
  editors.delete(s.id)
  s.dispose()
}

async function organized(change:Change, resultId:string) {
  if (change.action!=='extract' && change.action!=='restore' && change.action!=='delete') return
  const old = sessions.get(change.id)
  const active = old && current.value===old
  // A recovered receipt may arrive after the user has edited a different
  // revision. Never replace an editor holding a draft or an unresolved write.
  if (old?.status==='clean') releaseTab(old)
  updates.postMessage('tree')
  refreshVisible()
  if (change.action==='delete') {
    if (active && !current.value) {
      focusMode.value = false
      const next = [...sessions.keys()].find(id=>byId.value.has(id)) ?? notes.value[0]?.id
      if (next) await select(next,true)
      else window.history.replaceState(null,'','/')
    }
    warn('已移入回收站，子页面与附件已保留。')
    return
  }
  if (change.action==='extract' && active && !current.value && byId.value.has(change.id)) {
    await select(change.id,true)
    if (!sessions.has(change.id) || current.value!==sessions.get(change.id)) return
  }
  if (byId.value.has(resultId)) await select(resultId)
  if (change.action==='restore' && old && old.status!=='clean') {
    warn('页面已恢复。原输入仍在，保存前请对照当前版本。')
  } else warn(change.action==='extract' ? '已提取章节，原位置已换成子页链接。' : '已恢复页面。')
}

function askClose(id:string) {
  const s = sessions.get(id)
  if (!s || closingBusy.value) return
  if (s.status === 'saving') return warn('正在保存，请稍后再关闭。')
  closing.value = s
  closeError.value = ''
  if (s.status==='clean' || s.status==='recovery') void closeTab('keep')
  else display('close')
}

async function closeTab(choice:'save'|'keep'|'discard') {
  const s = closing.value
  if (!s || closingBusy.value) return
  closingBusy.value = true
  try {
    if (choice==='save') await s.save()
    else if (choice==='discard') await s.discard()
    else if (s.status!=='recovery') await s.flush()
    if (s.status!=='clean' && s.status!=='recovery' && !(choice==='keep' && s.draftSaved)) {
      closeError.value = s.message || '未能确认保存，请返回编辑器核对。'
      return
    }
    const ids = [...sessions.keys()]
    const index = ids.indexOf(s.id)
    const next = ids[index+1] || ids[index-1]
    releaseTab(s)
    closing.value = undefined
    modal.value?.close()
    if (!current.value) {
      focusMode.value = false
      if (next) await select(next,true)
      else window.history.replaceState(null,'','/')
    }
  } finally {
    closingBusy.value = false
  }
}
function mode(raw:boolean) {
  if (!editor() || source.value === raw) return
  source.value=raw
  editor()!.setSource(raw)
}
function toggleFocus() {
  focusMode.value = !focusMode.value
  editor()?.view.focus()
}
function tool(id:Action) {
  if (id === 'child' && current.value) void pageDialog.value?.open({kind:'create',parent:current.value.id,link:true})
  else if (id === 'pageLink') pickReference()
  else if (id === 'copyLink') copyReference()
  else if (id === 'image') picker.value?.click()
  else if (id !== 'child') editor()?.run(id)
}
async function attach() {
  const input = picker.value!
  const file = input.files?.[0]
  input.value=''
  if (file) {
    try { await editor()?.insertImage(file) }
    catch { warn('无法插入图片，请检查文件。') }
  }
}
function jump(n:number) {
  if (window.innerWidth < 850) hidden.value=true
  editor()?.jump(n)
}
function save() {
  if (!current.value || editor()?.view.composing || (readOnly.value && current.value.status!=='unknown')) return
  if (current.value.status === 'clean') warn('当前内容已保存')
  else if (current.value.status === 'conflict') display('compare')
  else if (current.value.impact) display('impact')
  else void current.value.save()
}
watch(()=>current.value?.impact, impact=>{
  if (impact && account.value && !inDialog()) display('impact')
})
function acceptImpact() {
  const s = current.value
  modal.value?.close()
  if (s?.impact) void s.save(s.impact.token)
}
function display(kind:typeof dialog.value) {
  dialog.value=kind
  modal.value?.showModal()
  confirming.value = true
}
function restore(){
  const s = current.value!
  s.restore()
  show(s,true)
}
async function discard(){
  const s = current.value!
  if (closingBusy.value) return
  closingBusy.value = true
  try {
    await s.discard()
    if (current.value !== s || sessions.get(s.id) !== s) return
    if (dialog.value==='discard') modal.value?.close()
    if (s.status==='clean') show(s,true)
    else warn(s.message || '无法重新读取笔记，已保留本机内容。')
  } finally { closingBusy.value = false }
}
function download(){
  const s=current.value!
  const content=s.status === 'recovery' ? s.draftText : s.text
  const a=document.createElement('a')
  const url=URL.createObjectURL(new Blob([content],{type:'text/markdown;charset=utf-8'}))
  a.href=url
  a.download=title.value+'.md'
  a.click()
  window.setTimeout(()=>URL.revokeObjectURL(url),1000)
}
function onKey(e:KeyboardEvent){
  if (!account.value || e.isComposing) return
  const mod=e.ctrlKey || e.metaKey
  if (cloud.value) {
    if (mod && e.key.toLowerCase()==='s') e.preventDefault()
    if (inDialog()) return
    if (mod && e.key.toLowerCase()==='k') { e.preventDefault(); knowledge.value?.focus() }
    if (e.key==='Escape') void showNotes()
    return
  }
  if (mod && e.key.toLowerCase()==='s') {
    e.preventDefault()
    if (!inDialog() && !closingBusy.value) save()
    return
  }
  if (inDialog() || closingBusy.value) return
  if (mod && e.key.toLowerCase()==='k') {
    e.preventDefault()
    void searchDialog.value?.open()
    return
  }
  if (!current.value || readOnly.value || current.value.status==='recovery') return
  // CodeMirror binds Mod-/ to toggling comments. Never let a view switch edit text.
  if (mod && e.key==='/') { e.preventDefault(); e.stopPropagation(); mode(!source.value) }
  if (mod && e.key.toLowerCase()==='f') {e.preventDefault(); e.stopPropagation(); tool('find')}
  if (e.key==='Escape' && !e.defaultPrevented && focusMode.value) toggleFocus()
}
function flushAll(){
  for (const s of sessions.values()) if (s.status!=='clean') void s.flush()
}
function beforeUnload(e:BeforeUnloadEvent) {
  flushAll()
  e.preventDefault()
  e.returnValue=true
}
const hasUnsaved = computed(()=>[...sessions.values()].some(s=>s.status!=='clean' && s.status!=='recovery'))
watch(()=>hasUnsaved.value || tree.onlyInMemory.value || graph.onlyInMemory.value, dirty => {
  if (dirty) window.addEventListener('beforeunload',beforeUnload)
  else window.removeEventListener('beforeunload',beforeUnload)
})
async function signOut() {
  if (leaving.value) return
  if ((tree.onlyInMemory.value || graph.onlyInMemory.value) && !window.confirm('操作尚未核实，退出会丢失本机核对标识。仍要退出吗？')) return
  if (hasUnsaved.value && !window.confirm('未保存的内容将作为草稿保留在本机，不会发布。确定退出登录？')) return
  leaving.value = true
  try {
    await Promise.all([...sessions.values()].filter(s => s.status !== 'clean').map(s => s.flush()))
    if ([...sessions.values()].some(s => s.status !== 'clean' && s.status !== 'recovery' && !s.draftSaved)) {
      warn('无法保留本机草稿。请先保存或导出未保存的内容。')
      return
    }
    rememberView()
    await logout()
    window.removeEventListener('beforeunload',beforeUnload)
    window.history.replaceState(null, '', '/')
    window.location.reload()
  } catch {
    warn('未能确认退出，请检查网络后重试。')
  } finally { leaving.value = false }
}
onDeactivated(() => {
  navigation++
  waiting.value = ''
  modal.value?.close()
  flushAll()
})
onActivated(() => {
  document.title = windowTitle.value
  if (cloud.value) return
  if (current.value) { editor()?.view.requestMeasure(); refreshVisible() }
  else void start()
})
onMounted(()=>{
  window.addEventListener('keydown',onKey,true)
  window.addEventListener('popstate',historyChanged)
  document.addEventListener('visibilitychange',refreshVisible)
  document.addEventListener('visibilitychange',flushAll)
  window.addEventListener('pagehide',flushAll)
})
onUnmounted(()=>{
  window.removeEventListener('keydown',onKey,true)
  window.removeEventListener('popstate',historyChanged)
  document.removeEventListener('visibilitychange',refreshVisible)
  updates.close()
  window.removeEventListener('pagehide',flushAll)
  document.removeEventListener('visibilitychange',flushAll)
  window.removeEventListener('beforeunload',beforeUnload)
  for(const ed of editors.values()) ed.destroy()
  for(const s of sessions.values()) s.dispose()
  window.clearTimeout(outlineTimer)
  window.clearTimeout(timer)
})
</script>

<template>
  <div class="workspace" :inert="leaving" :class="{focusMode}">
    <button v-if="!cloud && !hidden && !focusMode" class="scrim" aria-label="关闭导航" @click="hidden=true"></button>
    <aside v-show="!cloud && !hidden && !focusMode">
      <div class="brand"><img src="/static/cloud.svg" alt="">MyCloud</div>
      <button class="open-map" @click="showCloud()"><Network/>知识云图</button>
      <button class="quick-open" @click="searchDialog?.open()"><Search/>全局搜索<kbd>Ctrl K</kbd></button>
      <PageTree :notes="notes" :active="current?.id" :dirty="dirtyIds" :busy="busy || !!pending"
        @select="select" @refresh="refreshTree" @create="parent=>pageDialog?.open({kind:'create',parent})"
        @rename="id=>pageDialog?.open({kind:'rename',id})" @move="id=>pageDialog?.open({kind:'move',id})"
        @reorder="reorder" @organize="(mode,id)=>organizer?.open({mode,id})"/>
      <div class="rule"></div>
      <button class="side-label" :aria-expanded="outlineOpen" @click="outlineOpen=!outlineOpen">
        <AlignLeft/>文章大纲<component :is="outlineOpen ? ChevronDown : ChevronRight"/>
      </button>
      <div ref="outlinePane" v-show="outlineOpen" class="outline">
        <span v-if="!headings.length">输入标题后显示大纲</span>
        <button v-for="h in headings" :key="h.line" v-memo="[h.text,h.level,h.line===activeHeading?.line]" :class="{here:h.line===activeHeading?.line}"
          :title="h.text" :style="{paddingLeft:(12 + 13*(h.level-1))+'px'}"
          @click="jump(h.line)">{{ h.text }}</button>
      </div>
      <button class="hotkeys" :disabled="busy || !!pending" @click="organizer?.open({mode:'trash'})"><Trash2/>回收站</button>
      <button class="hotkeys" @click="display('shortcuts')"><Keyboard/>快捷键</button>
      <button class="hotkeys" :title="account?.username" @click="signOut"><LogOut/>退出登录</button>
    </aside>
    <Knowledge v-if="openedMap" v-show="cloud" ref="knowledge" :visible="cloud" :model="graph" :tree="tree"
      :selected="selectedPoint" @select="choosePoint" @back="showNotes()" @logout="signOut" @document="hit=>showNotes(undefined,hit.id,false,hit)" @read="item=>showNotes(item)" @repaired="published"/>
    <main v-show="!cloud">
      <header>
        <button v-if="!focusMode" class="icon" title="切换侧栏" aria-label="切换侧栏" @click="hidden=!hidden"><PanelLeft/></button>
        <span v-if="focusMode" class="crumb">{{ title }}</span>
        <template v-else>
          <div ref="tabs" class="tabs" role="tablist" aria-label="已打开的页面">
            <div class="tab" v-for="[id] in sessions" :key="id" :class="{chosen:id===current?.id}">
              <button role="tab" :aria-selected="id===current?.id" :aria-label="tabTitle(id)"
                :title="tree.path(id).map(n=>n.title).join(' / ')" @click="select(id)">
                <i v-if="dirtyIds.has(id)" title="未保存"></i><FileText v-else/>
                <span>{{ tabTitle(id) }}</span>
              </button>
              <button class="close-tab" :aria-label="'关闭：'+tabTitle(id)"
                @click="askClose(id)"><X/></button>
            </div>
          </div>
          <button class="icon new-page" title="新建根页面" aria-label="新建页面" :disabled="busy || !!pending"
            @click="pageDialog?.open({kind:'create',parent:null})"><Plus/></button>
        </template>
        <div class="actions">
          <div v-if="!focusMode" class="modes">
            <button :aria-pressed="!source" @click="mode(false)"><Notebook/>即时渲染</button>
            <button :aria-pressed="source" @click="mode(true)"><CodeXml/>源码</button>
          </div>
          <button class="icon" :title="focusMode?'退出专注  Esc':'专注写作'" aria-label="切换专注写作" @click="toggleFocus"><component :is="focusMode?Minimize2:Maximize2"/></button>
          <button class="save" title="Ctrl+S" @click="save"
            :disabled="!current || current.status==='saving' || current.status==='recovery' || (readOnly && current.status!=='unknown')">
            <Save/>{{ current?.status==='unknown' ? current.retry?'重试原保存':'核对结果' : current?.status==='conflict'?'对照版本':'保存' }}
          </button>
        </div>
      </header>
      <div v-if="!focusMode" class="tools" role="toolbar" aria-label="编辑工具">
        <template v-for="item in tools" :key="item.id">
          <span v-if="item.start" class="split"></span>
          <button class="icon" :title="item.name" :aria-label="item.name"
            :disabled="!current || readOnly || current.status==='recovery' || (item.id==='child' && (busy || !!pending))"
            @mousedown.prevent @click="tool(item.id)"><component :is="item.icon"/></button>
        </template>
        <input ref="picker" type="file" accept="image/png,image/jpeg,image/gif,image/webp" hidden @change="attach">
      </div>
      <div v-if="graph.pending.value || graph.warning.value" role="alert" class="notice">
        <CircleAlert/>{{ graph.warning.value || '知识点变更结果待核。' }}
        <button @click="showCloud()">前往知识云图</button>
      </div>
      <div v-if="pending && !busy || warning" role="alert" class="notice">
        <CircleAlert/>
        <span>{{ tree.onlyInMemory.value ? '操作标识仅在当前页，请勿刷新。' : '' }}{{ warning || (retry ? '未查到凭据，请只重试原操作。' : '页面树变更结果待核，请先核对，避免重复建页。') }}</span>
        <button v-if="pending" :disabled="busy" @click="checkTree">{{ retry ? '重试原操作' : '核对变更' }}</button>
        <button v-if="warning" :disabled="busy" @click="refreshTree">刷新页面树</button>
      </div>
      <div v-if="!focusMode && ancestors.length" class="path" aria-label="页面路径">
        <template v-for="page in ancestors" :key="page.id">
          <button :title="page.title" @click="select(page.id)">{{ page.title }}</button><ChevronRight/>
        </template>
        <span>{{ title }}</span>
      </div>
      <div v-if="lookup" class="lookup-bar">
        <button v-if="lookup.origin && (lookup.origin!==current || lookup.restore)" @click="backToReading">
          <ArrowLeft/><span>{{ lookup.origin===current ? '返回原位置' : '返回「'+tabTitle(lookup.origin.id)+'」' }}</span>
        </button>
        <span>{{ lookup.message }}</span>
        <button @click="searchDialog?.open()">继续搜索</button>
        <button class="icon" aria-label="收起搜索导航" @click="dismissLookup"><X/></button>
      </div>
      <div v-if="current?.message && current.status!=='recovery'" role="alert" class="notice">
        <CircleAlert/><span>{{ current.message }}</span>
        <button v-if="current.impact" @click="display('impact')">查看影响</button>
        <button @click="download">下载正文</button>
        <button v-if="current.status==='conflict'" @click="display('compare')">对照原文</button>
      </div>
      <div v-if="removed || awaitingChange" class="notice" role="alert">
        <CircleAlert/><span>{{ removed ? '此页已不在页面树中。当前内容仍保留，可下载正文或到回收站恢复。' : '整理结果待核对，暂时停止编辑来源页。' }}</span>
        <button @click="download">下载当前正文</button>
      </div>
      <section class="paper">
        <div ref="container" class="editors" :inert="readOnly || current?.status==='recovery'"></div>
        <div class="empty" v-if="error">{{ error }}<button @click="start">重试</button></div>
        <div class="empty" v-else-if="!current && !waiting && tree.version.value">
          <button v-if="notes.length" @click="searchDialog?.open()"><Search/>打开页面</button>
          <button v-else :disabled="busy || !!pending" @click="organizer?.open({mode:'trash'})"><Trash2/>从回收站恢复</button>
          <button @click="pageDialog?.open({kind:'create',parent:null})" :disabled="busy || !!pending"><Plus/>新建页面</button>
        </div>
        <div v-if="current?.status==='recovery'" class="restore">
          <div class="card">
            <h2>发现本机草稿</h2>
            <p>{{ current.unresolved ? '上次保存还没有确认。恢复后可以核对结果。' : '这份草稿尚未发布。恢复后仍需手动保存。' }}</p>
            <pre>{{ current.draftText.slice(0,350) || '（空白草稿）' }}</pre>
            <div class="row">
              <button @click="download">下载正文</button>
              <button v-if="!current.unresolved" @click="display('discard')">放弃草稿</button>
              <button class="primary" @click="restore">恢复草稿</button>
            </div>
          </div>
        </div>
        <div v-if="feedback" role="status" class="toast">{{ feedback }}</div>
      </section>
      <section v-if="!focusMode && children.length" class="child-pages">
        <button :aria-expanded="childList" @click="childList=!childList">
          <component :is="childList?ChevronDown:ChevronRight"/>子页面 · {{ children.length }}
        </button>
        <div v-if="childList">
          <button v-for="child in children" :key="child.id" @click="select(child.id)"><FileText/>{{ child.title }}</button>
        </div>
      </section>
      <footer v-if="current">
        <span class="status" :class="current.status" aria-live="polite">
          <CircleCheck v-if="current.status==='clean'"/><i v-else></i>{{ label }}
        </span>
        <button v-if="openedMap" @click="showCloud()"><Network/>返回云图</button>
        <button class="links-trigger" @click="showBacklinks"><Link2/>反向链接</button>
        <span class="stat">{{ current.text.length.toLocaleString() }} 字符</span>
        <span>行 {{ line }}，列 {{ column }}</span>
        <button class="icon" title="下载 Markdown 正文（不含附图）" aria-label="下载 Markdown 正文" @click="download"><Download/></button>
      </footer>
    </main>
    <SearchDialog ref="searchDialog" :tree="tree" @point="id=>showCloud(id)" @active="searching=$event" @pick="hit=>select(hit.id,false,hit)"/>
    <OrganizeDialog ref="organizer" :tree="tree" :unsafe="dirtyIds" @active="managing=$event" @completed="organized"/>
    <PageDialog ref="pageDialog" :tree="tree" @active="managing=$event" @created="created"/>
    <ReferenceDialog ref="referenceDialog" :tree="tree" @active="managing=$event"
      @copied="warn('已复制 Markdown 引用入口')"
      @repaired="published(); warn('已更新引用范围')"/>
    <dialog ref="modal" :class="{compare:dialog==='compare'}" @click.self="!closingBusy && modal?.close()"
      @close="confirming=false" @cancel="closingBusy && $event.preventDefault()">
      <div class="card">
        <button class="icon close" aria-label="关闭" :disabled="closingBusy" @click="modal?.close()"><X/></button>
        <template v-if="dialog==='shortcuts'">
          <h2>键盘快捷键</h2>
          <div class="shortcut" v-for="[action,keys] in [
            ['正文分段 / 段内换行','Enter / Shift + Enter'],
            ['插入链接或嵌入','[['],['全局搜索与最近访问','Ctrl + K'],['跳转到页面链接','Ctrl + 点击'],
            ['手动保存','Ctrl + S'],['切换即时渲染 / 源码','Ctrl + /'],['页内查找','Ctrl + F'],
            ['粗体 / 斜体','Ctrl + B / I'],['撤销 / 重做','Ctrl + Z / Ctrl + Shift + Z'],['退出专注','Esc']
          ]" :key="action"><span>{{action}}</span><kbd>{{keys}}</kbd></div>
        </template>
        <template v-else-if="dialog==='links'">
          <h2>反向链接</h2>
          <p v-if="linkStatus">{{ linkStatus }}</p>
          <div class="link-list">
            <button v-for="(item,i) in backlinks" :key="i" @click="openLine(item.id,item.revision,item.line)">
              <span>{{ item.title }}</span>
              <small v-if="item.point">知识点 · {{ item.anchor ? '第 '+(item.line+1)+' 行' : '整页' }}<template v-if="item.evidenceCount"> · {{ item.evidenceCount }} 处引用</template></small>
              <small v-else>{{ item.embed?'嵌入':'链接' }} · 第 {{ item.line+1 }} 行</small>
            </button>
          </div>
        </template>
        <template v-else-if="dialog==='impact'">
          <h2>保存会影响现有引用</h2>
          <p>以下 {{ current?.impact?.items.length }} 处引用或知识点依据将失效或需要重新定位。继续保存不会删除引用页或知识点。</p>
          <div class="link-list">
            <div v-for="(item,i) in current?.impact?.items" :key="i">
              <span>{{ item.title }}</span><small>{{ item.embed?'嵌入':'链接' }} · 第 {{ item.line+1 }} 行</small>
            </div>
          </div>
          <div class="row">
            <button @click="modal?.close()">取消</button>
            <button class="danger" @click="acceptImpact">确认影响并保存</button>
          </div>
        </template>
        <template v-else-if="dialog==='close' && closing">
          <h2>关闭未保存的页面？</h2>
          <p>「{{ tabTitle(closing.id) }}」的修改尚未确认。保留草稿后，可在本机再次打开时恢复。</p>
          <p v-if="closing.unresolved">原保存结果待核，不能放弃待核信息。</p>
          <p v-if="closeError" role="alert">{{ closeError }}</p>
          <div class="row">
            <button :disabled="closingBusy" @click="modal?.close()">取消</button>
            <button v-if="!closing.unresolved" :disabled="closingBusy" class="danger" @click="closeTab('discard')">放弃修改</button>
            <button :disabled="closingBusy" @click="closeTab('keep')">保留本机草稿</button>
            <button v-if="closing.status==='dirty'" class="primary" :disabled="closingBusy" @click="closeTab('save')">保存并关闭</button>
          </div>
        </template>
        <template v-else-if="dialog==='compare' && current">
          <h2>对照版本</h2>
          <p>保留需要的内容再载入服务端版本。此操作不会覆盖服务端。</p>
          <div class="versions"><div>当前输入<pre>{{ current.text }}</pre></div>
            <div>服务端版本<pre>{{ current.serverText }}</pre></div></div>
          <div class="row">
            <button @click="download">下载我的正文</button>
            <button @click="dialog='discard'">载入服务端版本</button>
            <button class="primary" @click="modal?.close()">保留输入</button>
          </div>
        </template>
        <template v-else>
          <h2>放弃本机修改？</h2>
          <p>将重新读取已保存的正文。本机草稿和未保存的附图将被丢弃。</p>
          <div class="row"><button :disabled="closingBusy" @click="modal?.close()">取消</button><button class="danger" :disabled="closingBusy" @click="discard">确认放弃</button></div>
        </template>
      </div>
    </dialog>
  </div>
</template>
