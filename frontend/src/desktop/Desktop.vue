<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, onMounted, ref, shallowReactive, shallowRef } from 'vue'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  ArrowLeft, Bold, Braces, Check, ChevronRight, CodeXml, FileText, FolderOpen, HardDrive,
  Heading1, Heading2, ImagePlus, Italic, List, Network, NotebookPen, PanelLeft, Quote,
  Redo2, Save, Search, Sigma, Table2, Undo2,
} from '@lucide/vue'
import { createEditor, outline, type Heading, type Tool } from '../editor'
import { openDocument, titles, type DocumentState, type PageId } from './document'

const Atlas=defineAsyncComponent(()=>import('./Atlas.vue'))
const tools: [Tool,string,typeof Bold][] = [
  ['undo','撤销',Undo2],['redo','重做',Redo2],['h1','一级标题',Heading1],['h2','二级标题',Heading2],
  ['bold','加粗',Bold],['italic','斜体',Italic],['quote','引用',Quote],['list','列表',List],
  ['block','代码块',Braces],['math','公式',Sigma],['table','表格',Table2],
]
const pages=shallowReactive(new Map<PageId,DocumentState>())
const editors=new Map<PageId,ReturnType<typeof createEditor>>()
const active=shallowRef<DocumentState>()
const editor=computed(()=>active.value && editors.get(active.value.id))
const sidebar=ref(true)
const source=ref(false)
const host=ref<HTMLElement>()
const imageInput=ref<HTMLInputElement>()
const inAtlas=ref(false)
const mountedAtlas=ref(false)
const headings=shallowRef<Heading[]>([])
const line=ref(1)
const lines=ref(1)
const opening=ref(false)
const failure=ref('')
const message=ref('')
const closing=ref<HTMLDialogElement>()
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

async function openNote(id:PageId) {
  if (opening.value) return
  opening.value=true
  failure.value=''
  try {
    let page=pages.get(id)
    if (!page) {
      page=await openDocument(id)
      const entry=createEditor(host.value!,page,source.value,(view,changed)=>{
        if (view!==editor.value?.view) return
        line.value=view.state.doc.lineAt(view.state.selection.main.head).number
        lines.value=view.state.doc.lines
        if (changed) {
          clearTimeout(outlineTimer)
          if (lines.value<3000) outlineTimer=window.setTimeout(refreshOutline,350)
          else if (headings.value.length) headings.value=[]
        }
      },warn,(target,anchor)=>{
        if (!anchor && Object.hasOwn(titles,target)) void openNote(target as PageId)
        else warn('桌面验证版仅可打开三篇样例笔记')
      },null,()=>warn('引用选择器暂未迁入桌面验证版'))
      editors.set(id,entry)
      pages.set(id,page)
    }
    inAtlas.value=false
    for (const [key,entry] of editors) entry.view.dom.hidden=key!==id
    active.value=page
    await nextTick()
    const entry=editors.get(id)!
    if (source.value!==entry.view.dom.classList.contains('raw')) entry.setSource(source.value)
    entry.view.requestMeasure()
    const state=entry.view.state
    line.value=state.doc.lineAt(state.selection.main.head).number
    lines.value=state.doc.lines
    refreshOutline()
    if (!page.recovery) entry.view.focus()
  } catch (error) {
    failure.value=String(error)
  } finally {
    opening.value=false
  }
}

function toggleSource() {
  source.value=!source.value
  editor.value?.setSource(source.value)
}

async function recover(useDraft:boolean) {
  const page=active.value!, view=editor.value!.view
  const draft=page.recovery!
  page.recovery=undefined
  if (useDraft) {
    for (const item of draft.assets) if (!page.assets.some(a=>a.name===item.name)) page.assets.push(item)
    view.dispatch({changes:{from:0,to:view.state.doc.length,insert:draft.text},userEvent:'input'})
  }
  await page.flush()
  view.focus()
}

function insertImage() {
  const input=imageInput.value!
  if (input.files?.length) void editor.value?.insertImage(input.files[0])
  input.value=''
}

function keydown(event:KeyboardEvent) {
  if (!(event.ctrlKey || event.metaKey) || event.isComposing || closing.value?.open) return
  if (!['s','/'].includes(event.key.toLowerCase())) return
  event.preventDefault()
  if (inAtlas.value || active.value?.recovery) return
  if (event.key==='/') toggleSource()
  else void active.value?.save()
}

const dirty=computed(()=>[...pages.values()].filter(page=>page.dirty))
const saving=computed(()=>[...pages.values()].some(page=>page.writing))
const leaving=ref(false)
async function exit(keepDrafts:boolean) {
  if (leaving.value || saving.value) return
  leaving.value=true
  try {
    for (const page of dirty.value) {
      if (keepDrafts) await page.flush()
      else await page.save()
      if (page.dirty && (!keepDrafts || !page.draftSaved)) return
    }
    await getCurrentWindow().destroy()
  } finally {
    leaving.value=false
  }
}

onMounted(async()=>{
  window.addEventListener('keydown',keydown)
  try {
    await getCurrentWindow().onCloseRequested(event=>{
      if (!dirty.value.length && !saving.value) return
      event.preventDefault()
      if (!closing.value?.open) closing.value?.showModal()
    })
    await openNote('welcome')
  } catch (error) {
    failure.value='桌面窗口初始化失败：'+String(error)
  }
})
</script>

<template>
  <div class="workspace desktop">
    <aside v-if="sidebar">
      <div class="brand"><img src="/static/cloud.svg" alt="">MyCloud <small>D1</small></div>
      <button class="entry" :aria-pressed="inAtlas" :disabled="opening"
        @click="mountedAtlas=true; inAtlas=true"><Network/>知识云图</button>
      <div class="side-label"><FolderOpen/>本地样例</div>
      <button v-for="(title,id) in titles" :key="id" class="entry" :aria-pressed="!inAtlas && active?.id===id"
        :disabled="opening" @click="openNote(id)">
        <NotebookPen v-if="id==='scratch'"/><FileText v-else/>{{ title }}
        <i v-if="pages.get(id)?.dirty" title="未保存"></i>
      </button>
      <template v-if="!inAtlas && headings.length">
        <div class="side-label">本篇大纲</div>
        <div class="outline">
          <button v-for="h in headings" :key="h.line" :style="{paddingLeft:(h.level*11)+'px'}"
            :title="h.text" @click="editor?.jump(h.line)">{{ h.text }}</button>
        </div>
      </template>
      <div class="device"><HardDrive/>本机存储 · 独立试写库</div>
    </aside>
    <main>
      <header>
        <button class="icon" title="切换侧栏" aria-label="切换侧栏" @click="sidebar=!sidebar"><PanelLeft/></button>
        <div class="crumb">
          <span>MyCloud</span><ChevronRight/>
          {{ inAtlas ? '知识云图' : active ? titles[active.id] : '本地样例' }}
        </div>
        <div class="actions" v-if="active && !inAtlas">
          <div class="modes" :inert="!!active.recovery">
            <button :aria-pressed="!source" @click="source && toggleSource()">即时编辑</button>
            <button :aria-pressed="source" @click="!source && toggleSource()"><CodeXml/>源码</button>
          </div>
          <button class="save" title="保存到本机 (Ctrl+S)" :disabled="active.writing || !active.dirty || !!active.recovery"
            @click="active.save"><Save/>{{ active.writing?'保存中':'保存' }}</button>
        </div>
        <button v-else-if="active" class="actions" @click="openNote(active.id)"><ArrowLeft/>返回笔记</button>
      </header>
      <Atlas v-if="mountedAtlas" v-show="inAtlas" @open="openNote"/>
      <div v-show="!inAtlas" class="writing">
        <div v-if="active" class="tools" :inert="!!active.recovery">
          <button v-for="[tool,label,icon] in tools" :key="tool" class="icon" :title="label" :aria-label="label"
            @click="editor?.run(tool)"><component :is="icon"/></button>
          <button class="icon" aria-label="插入图片" title="插入图片" @click="imageInput?.click()"><ImagePlus/></button>
          <input ref="imageInput" type="file" hidden accept="image/png,image/jpeg,image/gif,image/webp" @change="insertImage">
          <button class="icon" aria-label="查找" title="查找 (Ctrl+F)" @click="editor?.run('find')"><Search/></button>
        </div>
        <div v-if="failure || active?.error" role="alert" class="notice">{{ failure || active?.error }}</div>
        <div class="paper">
          <div ref="host" class="editors" :inert="!!active?.recovery"></div>
          <div v-if="active?.recovery" class="restore">
            <div class="card">
              <h2>发现上次未保存的草稿</h2>
              <p>{{ active.recovery.revision===active.revision ? '恢复后仍需手动保存。' : '正文修订已变化。请先对照，恢复仅替换编辑区。' }}</p>
              <pre v-if="active.recovery.revision!==active.revision">{{ active.text }}</pre>
              <pre>{{ active.recovery.text }}</pre>
              <div class="row"><button @click="recover(false)">丢弃草稿</button><button class="primary" @click="recover(true)">恢复草稿</button></div>
            </div>
          </div>
        </div>
        <footer v-if="active">
          <div class="status">
            <i v-if="active.dirty"></i><Check v-else/>
            {{ active.writing?'正在保存':active.recovery?'等待核对草稿':active.dirty?(active.draftSaved?'草稿已保留 · 未正式保存':'未保存'):'已保存到本机' }}
          </div>
          <span class="stat">第 {{ line }} 行 / 共 {{ lines }} 行　 ·　修订 {{ active.revision }}</span>
        </footer>
      </div>
    </main>
    <div v-if="message" class="toast" role="status">{{ message }}</div>
    <dialog ref="closing">
      <div class="card">
        <h2>{{ saving ? '正在保存…' : '关闭 MyCloud？' }}</h2>
        <p v-for="page in dirty" :key="page.id">{{ titles[page.id] }} · {{ page.error || '有未保存内容' }}</p>
        <div class="row">
          <button @click="closing?.close()">取消</button>
          <button :disabled="saving || leaving" @click="exit(true)">保留草稿退出</button>
          <button class="primary" :disabled="saving || leaving" @click="exit(false)">保存并退出</button>
        </div>
      </div>
    </dialog>
  </div>
</template>

<style scoped>
.desktop {
  --ink:#243c3c; --accent:#14675f; --muted:#657774; --pale:#deefeb;
  --sidebar:#f5f8f7; --line:#e2e9e6;
}
.desktop aside { position:static }
.brand small { color:var(--muted); font:11px var(--mono); background:#e7efeb; border-radius:5px; padding:3px 5px }
.entry { justify-content:flex-start; padding:0 11px; height:39px; gap:11px; flex-shrink:0; margin-bottom:3px }
.entry[aria-pressed=true] { color:var(--accent); background:#dceee8; font-weight:600 }
.entry i { margin-left:auto }
.side-label { margin:18px 0 4px; font-size:12px }
.device { margin-top:auto; display:flex; align-items:center; gap:9px; padding:18px 9px; color:var(--muted); font-size:12px }
.device svg { width:16px }
.writing { flex:1; min-height:0; display:flex; flex-direction:column }
.actions { margin-left:auto }
.crumb span { color:var(--muted) }
.tools { padding:5px 16px; justify-content:center; border-bottom:1px solid var(--line); overflow-x:auto }
.tools button { flex:none }
.status { color:var(--accent) }
.toast { z-index:3 }
button.save:not(:disabled):hover,button.primary:hover { background:#0c504a }
</style>
