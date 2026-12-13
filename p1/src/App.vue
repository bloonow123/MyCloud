<script setup lang="ts">
import { computed, defineAsyncComponent, onMounted, onUnmounted, ref, shallowReactive, shallowRef, watch } from 'vue'
import type { EditorView } from '@codemirror/view'
import {
  AlignLeft, Bold, ChevronDown, ChevronRight, CircleAlert, CircleCheck, CodeXml,
  Download, FilePenLine, FileText, FlaskConical, FolderOpen, Heading1, Heading2, ImagePlus,
  Italic, Keyboard, Link2, List, Maximize2, Minimize2, Network, Notebook, PanelLeft,
  Redo2, Save, ScrollText, Search, Sigma, SquareCode, Table2, TextQuote, Undo2, X,
} from '@lucide/vue'
import { createEditor, outline, type Heading, type Tool } from './editor'
import { openSession, type Session } from './session'

const ReferenceLab = defineAsyncComponent(() => import('./ReferenceLab.vue'))
const MapLab = defineAsyncComponent(() => import('./MapLab.vue'))
const labNames = {references:'引用实验', map:'云图实验'}
type Lab = keyof typeof labNames
const inLab = ref<Lab|null>(location.hash==='#references'?'references':location.hash==='#map'?'map':null)
const loaded = shallowReactive(new Set<Lab>(inLab.value ? [inLab.value] : []))
function toggleLab(next:Lab|null) {
  if (next) {
    void current.value?.flush()
    loaded.add(next)
  }
  inLab.value = next
  window.history.replaceState(null, '', '#' + (next || current.value?.id || 'precision'))
  document.title = (next ? labNames[next] : title.value) + ' · MyCloud'
  if (!next) editor()?.view.requestMeasure()
}

type Note = { id: string, title: string }
type Editor = ReturnType<typeof createEditor>
const tools: {id:Tool|'image', name:string, icon:typeof Bold, start?:boolean}[] = [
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
  {id:'image',name:'插入图片',icon:ImagePlus},
  {id:'table',name:'表格',icon:Table2},
  {id:'math',name:'数学公式',icon:Sigma},
  {id:'block',name:'代码块',icon:SquareCode},
  {id:'find',name:'查找  Ctrl+F',icon:Search,start:true},
]
const notes = ref<Note[]>([])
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
const dialog = ref<'shortcuts'|'discard'|'compare'>('shortcuts')
const error = ref('')
const waiting = ref('')
const feedback = ref('')
const headings = shallowRef<Heading[]>([])
const outlinePane = ref<HTMLElement>()
const line = ref(1)
const column = ref(1)
const topLine = ref(1)
const title = computed(() => notes.value.find(n=>n.id === current.value?.id)?.title || '试写空间')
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
  if (old) old.view.dom.hidden = true
  if (reset) {
    editors.get(s.id)?.destroy()
    editors.delete(s.id)
  }
  current.value = s
  let entry = editors.get(s.id)
  if (!entry) {
    entry = createEditor(container.value!, s, source.value, update, warn)
    editors.set(s.id, entry)
    const view = entry.view
    view.scrollDOM.addEventListener('scroll', () => markPosition(view),{passive:true})
  }
  const view = entry.view
  view.dom.hidden = false
  if (view.dom.classList.contains('raw') !== source.value) entry.setSource(source.value)
  window.clearTimeout(outlineTimer)
  headings.value=outline(s.text)
  update(view,false)
  if (!inLab.value) document.title = title.value + ' · MyCloud'
  view.requestMeasure()
  requestAnimationFrame(()=>markPosition(view))
}

async function select(id:string) {
  if (waiting.value || modal.value?.open) return
  if (window.innerWidth < 850) hidden.value = true
  if (current.value?.id === id) return
  waiting.value = id
  error.value = ''
  void current.value?.flush()
  try {
    const s = sessions.get(id) || await openSession(id)
    sessions.set(id,s)
    show(s)
    if (!inLab.value) window.history.replaceState(null, '', '#' + id)
  } catch(e) {
    const msg = e instanceof Error ? e.message : '无法打开笔记'
    if (current.value) warn(msg)
    else error.value = msg
  } finally { waiting.value='' }
}
async function start(){
  try {
    const result = await fetch('/api/notes')
    if (!result.ok) throw new Error()
    notes.value = (await result.json()).notes
    await select(notes.value.find(n => n.id === location.hash.slice(1))?.id || 'precision')
  } catch { error.value = '无法连接本机工作区，请检查服务是否已启动。' }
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
function tool(id:Tool|'image') {
  if (id === 'image') picker.value?.click()
  else editor()?.run(id)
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
  if (!current.value || editor()?.view.composing) return
  if (current.value.status === 'clean') warn('当前内容已保存')
  else if (current.value.status === 'conflict') display('compare')
  else void current.value.save()
}
function display(kind:typeof dialog.value) {
  dialog.value=kind
  modal.value?.showModal()
}
function restore(){
  const s = current.value!
  s.restore()
  show(s,true)
}
async function discard(){
  const s = current.value!
  await s.discard()
  modal.value?.close()
  if (s.status==='clean') show(s,true)
  else warn(s.message || '无法重新读取笔记，已保留本机内容。')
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
  if (inLab.value || e.isComposing) return
  const mod=e.ctrlKey || e.metaKey
  if (mod && e.key.toLowerCase()==='s') {
    e.preventDefault()
    if (!modal.value?.open) save()
    return
  }
  if (modal.value?.open || !current.value || current.value.status==='recovery') return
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
watch(hasUnsaved, dirty => {
  if (dirty) window.addEventListener('beforeunload',beforeUnload)
  else window.removeEventListener('beforeunload',beforeUnload)
})
onMounted(()=>{
  if (inLab.value) document.title = labNames[inLab.value] + ' · MyCloud'
  window.addEventListener('keydown',onKey,true)
  document.addEventListener('visibilitychange',flushAll)
  window.addEventListener('pagehide',flushAll)
  void start()
})
onUnmounted(()=>{
  window.removeEventListener('keydown',onKey,true)
  window.removeEventListener('pagehide',flushAll)
  document.removeEventListener('visibilitychange',flushAll)
  window.removeEventListener('beforeunload',beforeUnload)
  for(const ed of editors.values()) ed.destroy()
  window.clearTimeout(outlineTimer)
  window.clearTimeout(timer)
})
</script>

<template>
  <ReferenceLab v-if="loaded.has('references')" v-show="inLab==='references'" @close="toggleLab(null)"/>
  <MapLab v-if="loaded.has('map')" v-show="inLab==='map'" @close="toggleLab(null)"/>
  <div v-show="!inLab" class="workspace" :class="{focusMode}">
    <button v-if="!hidden && !focusMode" class="scrim" aria-label="关闭导航" @click="hidden=true"></button>
    <aside v-show="!hidden && !focusMode">
      <div class="brand"><img src="/static/cloud.svg" alt="">MyCloud</div>
      <div class="side-label"><FolderOpen/>试写空间</div>
      <nav aria-label="笔记">
        <button v-for="n in notes" :key="n.id" :class="{active:n.id===current?.id}"
          :aria-current="n.id===current?.id?'page':undefined" @click="select(n.id)">
          <component :is="n.id==='scratch'?FilePenLine:n.id==='long'?ScrollText:FileText"/>
          <span>{{ n.title }}</span>
          <i v-if="sessions.has(n.id) && sessions.get(n.id)?.status!=='clean'" title="未保存"></i>
        </button>
      </nav>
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
      <button class="hotkeys" @click="toggleLab('references')"><FlaskConical/>引用实验</button>
      <button class="hotkeys" @click="toggleLab('map')"><Network/>云图实验</button>
      <button class="hotkeys" @click="display('shortcuts')"><Keyboard/>快捷键</button>
    </aside>
    <main>
      <header>
        <button v-if="!focusMode" class="icon" title="切换侧栏" aria-label="切换侧栏" @click="hidden=!hidden"><PanelLeft/></button>
        <span class="crumb"><span>试写空间</span><ChevronRight/>{{ title }}</span>
        <div class="actions">
          <div v-if="!focusMode" class="modes">
            <button :aria-pressed="!source" @click="mode(false)"><Notebook/>即时渲染</button>
            <button :aria-pressed="source" @click="mode(true)"><CodeXml/>源码</button>
          </div>
          <button class="icon" :title="focusMode?'退出专注  Esc':'专注写作'" aria-label="切换专注写作" @click="toggleFocus"><component :is="focusMode?Minimize2:Maximize2"/></button>
          <button class="save" title="Ctrl+S" @click="save"
            :disabled="!current || current.status==='saving' || current.status==='recovery'">
            <Save/>{{ current?.status==='unknown' ? current.retry?'重试原保存':'核对结果' : current?.status==='conflict'?'对照版本':'保存' }}
          </button>
        </div>
      </header>
      <div v-if="!focusMode" class="tools" role="toolbar" aria-label="编辑工具">
        <template v-for="item in tools" :key="item.id">
          <span v-if="item.start" class="split"></span>
          <button class="icon" :title="item.name" :aria-label="item.name" :disabled="!current || current.status==='recovery'"
            @mousedown.prevent @click="tool(item.id)"><component :is="item.icon"/></button>
        </template>
        <input ref="picker" type="file" accept="image/png,image/jpeg,image/gif,image/webp" hidden @change="attach">
      </div>
      <div v-if="current?.message && current.status!=='recovery'" role="alert" class="notice">
        <CircleAlert/><span>{{ current.message }}</span>
        <button @click="download">下载正文</button>
        <button v-if="current.status==='conflict'" @click="display('compare')">对照原文</button>
      </div>
      <section class="paper">
        <div ref="container" class="editors" :inert="current?.status==='recovery'"></div>
        <div class="empty" v-if="error">{{ error }}<button @click="start">重试</button></div>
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
      <footer v-if="current">
        <span class="status" :class="current.status" aria-live="polite">
          <CircleCheck v-if="current.status==='clean'"/><i v-else></i>{{ label }}
        </span>
        <span class="stat">{{ current.text.length.toLocaleString() }} 字符</span>
        <span>行 {{ line }}，列 {{ column }}</span>
        <button class="icon" title="下载 Markdown 正文（不含附图）" aria-label="下载 Markdown 正文" @click="download"><Download/></button>
      </footer>
    </main>
    <dialog ref="modal" :class="{compare:dialog==='compare'}" @click.self="modal?.close()">
      <div class="card">
        <button class="icon close" aria-label="关闭" @click="modal?.close()"><X/></button>
        <template v-if="dialog==='shortcuts'">
          <h2>键盘快捷键</h2>
          <div class="shortcut" v-for="[action,keys] in [
            ['手动保存','Ctrl + S'],['切换即时渲染 / 源码','Ctrl + /'],['页内查找','Ctrl + F'],
            ['粗体 / 斜体','Ctrl + B / I'],['撤销 / 重做','Ctrl + Z / Ctrl + Shift + Z'],['退出专注','Esc']
          ]" :key="action"><span>{{action}}</span><kbd>{{keys}}</kbd></div>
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
          <div class="row"><button @click="modal?.close()">取消</button><button class="danger" @click="discard">确认放弃</button></div>
        </template>
      </div>
    </dialog>
  </div>
</template>
