<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, onMounted, ref, shallowReactive, shallowRef, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  ArrowLeft, Bold, Braces, Check, ChevronRight, CodeXml, FilePlus2, FileText, HardDrive,
  Heading1, Heading2, ImagePlus, Italic, Link2, List, Network, PanelLeft, Plus, Quote,
  Redo2, Save, Search, Sigma, Table2, Undo2, X,
} from '@lucide/vue'
import { createEditor, outline, pageLink, type Heading, type Tool } from '../editor'
import PageTree from '../PageTree.vue'
import PageDialog from '../PageDialog.vue'
import type { Page } from '../tree'
import { useDesktopTree } from './tree'
import { openDocument, type DocumentState, type PageId } from './document'
import LibraryPicker from './LibraryPicker.vue'

const Atlas=defineAsyncComponent(()=>import('./Atlas.vue'))
type Library={id:string; name:string; pages:Page[]; treeVersion:number}
const library=shallowRef<Library>()
const tree=useDesktopTree()
const {notes,byId,busy,pending,retry,warning}=tree
const pageDialog=ref<InstanceType<typeof PageDialog>>()
const managing=ref(false)
const tabs=ref<HTMLElement>()
const childList=ref<HTMLDetailsElement>()
const linkDialog=ref<HTMLDialogElement>()
const linkFilter=ref('')
const linkTargets=computed(()=>notes.value.filter(n=>n.id!==active.value?.id &&
  n.title.toLocaleLowerCase().includes(linkFilter.value.trim().toLocaleLowerCase())))
let replaceTrigger=false
const picking=ref(true)
const switching=ref(true)
const selectionError=ref('')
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
const closingPage=shallowRef<DocumentState>()
const recovering=ref(false)
const ancestors=computed(()=>tree.path(active.value?.id ?? null).slice(0,-1))
const children=computed(()=>notes.value.filter(n=>n.parent===active.value?.id))
const treeBlocked=computed(()=>busy.value || !!pending.value || opening.value || recovering.value)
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

async function openNote(id:PageId) {
  if (opening.value || !library.value || recovering.value) return
  if (active.value?.id!==id) flushActiveDraft()
  opening.value=true
  failure.value=''
  try {
    let page=pages.get(id)
    if (!page) {
      page=await openDocument(library.value.id,id)
      const entry=createEditor(host.value!,page,false,(view,changed)=>{
        if (view!==editor.value?.view) return
        line.value=view.state.doc.lineAt(view.state.selection.main.head).number
        lines.value=view.state.doc.lines
        if (changed) {
          clearTimeout(outlineTimer)
          if (lines.value<3000) outlineTimer=window.setTimeout(refreshOutline,350)
          else if (headings.value.length) headings.value=[]
        }
      },warn,(target,anchor)=>{
        if (!anchor && byId.value.has(target)) void openNote(target)
        else warn('未找到对应页面或暂不支持此定位')
      },null,()=>pickLink(true))
      editors.set(id,entry)
      pages.set(id,page)
    }
    inAtlas.value=false
    if (childList.value && active.value?.id!==id) childList.value.open=false
    for (const [key,entry] of editors) entry.view.dom.hidden=key!==id
    active.value=page
    await nextTick()
    const entry=editors.get(id)!
    source.value=entry.view.dom.classList.contains('raw')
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
  if (recovering.value) return
  const page=active.value!, view=editor.value!.view
  const draft=page.recovery!
  recovering.value=true
  try {
    if (useDraft) {
      for (const item of draft.assets) if (!page.assets.some(a=>a.name===item.name)) page.assets.push(item)
      view.dispatch({changes:{from:0,to:view.state.doc.length,insert:draft.text},userEvent:'input'})
      page.recovery=undefined
      await page.flush()
    } else await page.discard()
    await nextTick()
    view.focus()
  } catch(error) {
    warn(String(error))
  } finally {
    recovering.value=false
  }
}

function pickLink(trigger=false) {
  if (!active.value || active.value.recovery || picking.value || inAtlas.value) return
  linkFilter.value=''
  replaceTrigger=trigger
  linkDialog.value?.showModal()
}

function insertLink(page:Page) {
  linkDialog.value?.close()
  editor.value?.insertLink(pageLink(page.id,page.title),false,replaceTrigger)
}

function confirmLink(event:KeyboardEvent) {
  if (event.isComposing || linkTargets.value.length!==1) return
  // Closing the dialog returns focus before WebView2 applies Enter's default edit.
  event.preventDefault()
  insertLink(linkTargets.value[0])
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
  if (result?.command.action==='create') await openNote(result.id)
}

function insertImage() {
  const input=imageInput.value!
  if (input.files?.length) void editor.value?.insertImage(input.files[0])
  input.value=''
}

function keydown(event:KeyboardEvent) {
  if (picking.value || leaving.value || !(event.ctrlKey || event.metaKey) || event.isComposing || document.querySelector('dialog[open]')) return
  const key=event.key.toLowerCase()
  if (!['s','/','w','n','tab'].includes(key)) return
  event.preventDefault()
  if (inAtlas.value || opening.value || recovering.value) return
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
  if (active.value.recovery) return
  if (key==='/') toggleSource()
  else void active.value?.save()
}

const dirty=computed(()=>[...pages.values()].filter(page=>page.dirty))
const dirtyIds=computed(()=>new Set(dirty.value.map(p=>p.id)))
const saving=computed(()=>[...pages.values()].some(page=>page.writing))
const leaving=ref(false)
const unresolved=computed(()=>dirty.value.some(page=>page.pending))

async function showLibrary(selected:Library) {
  clearTimeout(outlineTimer)
  for (const entry of editors.values()) entry.destroy()
  editors.clear()
  pages.clear()
  active.value=undefined
  mountedAtlas.value=false
  inAtlas.value=false
  sidebar.value=true
  source.value=false
  headings.value=[]
  library.value=selected
  await tree.attach({library:selected.id,treeVersion:selected.treeVersion,notes:selected.pages})
  picking.value=false
  await nextTick()
  await openNote(notes.value[0].id)
}

async function choose(action:'open'|'create'|'samples') {
  if (switching.value || opening.value || saving.value || busy.value || recovering.value) return
  switching.value=true
  selectionError.value=''
  try {
    // While the picker is visible the old editor is hidden, not destroyed.
    // A failed or cancelled selection must leave its views and lock intact.
    for (const page of dirty.value) {
      await page.flush()
      if (page.dirty && !page.draftSaved) {
        selectionError.value='草稿尚未保留，请返回原知识库手动保存。'
        return
      }
    }
    const selected=await invoke<Library|null>('select_library',{action,current:library.value?.id ?? null})
    if (selected) await showLibrary(selected)
  } catch (error) {
    selectionError.value=String(error)
  } finally {
    switching.value=false
  }
}

async function removeTab(page:DocumentState) {
  const ids=[...pages.keys()]
  const index=ids.indexOf(page.id)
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
      else await page.save()
      if (page.dirty && (action!=='keep' || !page.draftSaved)) return
    }
    if (target) {
      closing.value?.close()
      await removeTab(target)
    } else {
      await getCurrentWindow().destroy()
    }
  } catch (error) {
    warn(String(error))
  } finally {
    leaving.value=false
  }
}

onMounted(async()=>{
  window.addEventListener('keydown',keydown)
  window.addEventListener('pagehide',flushActiveDraft)
  try {
    await getCurrentWindow().onCloseRequested(event=>{
      if (switching.value || busy.value || managing.value || recovering.value || closing.value?.open) {
        event.preventDefault()
        return
      }
      if (!dirty.value.length && !saving.value) return
      event.preventDefault()
      closingPage.value=undefined
      linkDialog.value?.close()
      if (!closing.value?.open) closing.value?.showModal()
    })
    const current=await invoke<Library|null>('current_library')
    if (current) await showLibrary(current)
  } catch (error) {
    selectionError.value='桌面窗口初始化失败：'+String(error)
  } finally {
    switching.value=false
  }
})
</script>

<template>
  <div class="workspace desktop">
    <LibraryPicker v-if="picking" :current="library?.name" :busy="switching" :error="selectionError"
      @choose="choose" @back="picking=false; selectionError=''; editor?.view.focus()"/>
    <aside v-if="library" v-show="sidebar && !picking" :key="library.id">
      <div class="brand"><img src="/static/cloud.svg" alt="">MyCloud</div>
      <button v-if="byId.has('welcome')" class="entry" :aria-pressed="inAtlas" :disabled="opening"
        @click="flushActiveDraft(); mountedAtlas=true; inAtlas=true"><Network/>知识云图</button>
      <PageTree :notes="notes" :active="active?.id" :dirty="dirtyIds" :busy="treeBlocked" :allow-organize="false"
        @select="openNote" @refresh="tree.refresh" @reorder="tree.reorder"
        @create="parent=>pageDialog?.open({kind:'create',parent})"
        @rename="id=>pageDialog?.open({kind:'rename',id})"
        @move="id=>pageDialog?.open({kind:'move',id})"/>
      <template v-if="!inAtlas && headings.length">
        <div class="side-label">本篇大纲</div>
        <div class="outline">
          <button v-for="h in headings" :key="h.line" :style="{paddingLeft:(h.level*11)+'px'}"
            :title="h.text" @click="editor?.jump(h.line)">{{ h.text }}</button>
        </div>
      </template>
      <button class="device" :disabled="opening || saving || busy || recovering" :title="library.name" @click="picking=true">
        <HardDrive/><span>{{ library.name }}</span>切换知识库
      </button>
    </aside>
    <main v-show="!picking">
      <header>
        <button class="icon" title="切换侧栏" aria-label="切换侧栏" @click="sidebar=!sidebar"><PanelLeft/></button>
        <div v-if="inAtlas" class="crumb"><span>{{ library?.name }}</span><ChevronRight/>知识云图</div>
        <template v-else>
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
        </template>
        <div class="actions" v-if="active && !inAtlas">
          <div class="modes" :inert="!!active.recovery">
            <button :aria-pressed="!source" @click="source && toggleSource()">即时编辑</button>
            <button :aria-pressed="source" @click="!source && toggleSource()"><CodeXml/>源码</button>
          </div>
          <button class="save" title="保存到本机 (Ctrl+S)" :disabled="active.writing || !active.dirty || !!active.recovery"
            @click="active.save"><Save/>{{ active.writing?'处理中':active.pending?(active.retry?'重试原保存':'核对保存'):'保存' }}</button>
        </div>
        <button v-else-if="inAtlas" class="actions" @click="active ? openNote(active.id) : inAtlas=false"><ArrowLeft/>返回笔记</button>
      </header>
      <div v-if="warning || pending" role="alert" class="notice">
        <span>{{ warning || (busy?'正在核对页面变更…':'页面变更结果待核。') }}</span>
        <button v-if="pending" :disabled="busy" @click="reconcileTree">{{ retry?'重试原操作':'核对变更' }}</button>
      </div>
      <Atlas v-if="mountedAtlas" v-show="inAtlas" @open="openNote"/>
      <div v-show="!inAtlas" class="writing">
        <div v-if="active" class="tools" :inert="!!active.recovery">
          <button v-for="[tool,label,icon] in tools" :key="tool" class="icon" :title="label" :aria-label="label"
            @click="editor?.run(tool)"><component :is="icon"/></button>
          <button class="icon" aria-label="插入图片" title="插入图片" @click="imageInput?.click()"><ImagePlus/></button>
          <input ref="imageInput" type="file" hidden accept="image/png,image/jpeg,image/gif,image/webp" @change="insertImage">
          <button class="icon" aria-label="插入页面链接" title="插入页面链接" @click="pickLink()"><Link2/></button>
          <button class="icon" aria-label="新建子页面并插入链接" title="新建子页面并插入链接" :disabled="treeBlocked"
            @click="pageDialog?.open({kind:'create',parent:active.id,link:true})"><FilePlus2/></button>
          <button class="icon" aria-label="查找" title="查找 (Ctrl+F)" @click="editor?.run('find')"><Search/></button>
        </div>
        <div v-if="failure || active?.error" role="alert" class="notice">{{ failure || active?.error }}</div>
        <div v-if="active && ancestors.length" class="path" aria-label="页面路径">
          <template v-for="page in ancestors" :key="page.id">
            <button @click="openNote(page.id)">{{ page.title }}</button><ChevronRight/>
          </template>
          <span>{{ byId.get(active.id)?.title }}</span>
        </div>
        <div class="paper">
          <div ref="host" class="editors" :inert="!!active?.recovery"></div>
          <div v-if="!active && !opening" class="empty">
            <button :disabled="treeBlocked" @click="pageDialog?.open({kind:'create',parent:null})"><Plus/>新建根页面</button>
            <button @click="sidebar=true">从侧栏打开已有笔记</button>
          </div>
          <div v-if="active?.recovery" class="restore">
            <div class="card">
              <h2>发现上次未保存的草稿</h2>
              <p v-if="active.pending">上次保存待核。恢复输入后可继续核对，不会自动提交。</p>
              <p v-else>{{ active.recovery.revision===active.revision ? '恢复后仍需手动保存。' : '正文修订已变化。请先对照，恢复仅替换编辑区。' }}</p>
              <pre v-if="active.recovery.revision!==active.revision">{{ active.text }}</pre>
              <pre>{{ active.recovery.text }}</pre>
              <div class="row" :inert="recovering">
                <button :disabled="active.pending" @click="recover(false)">丢弃草稿</button>
                <button class="primary" @click="recover(true)">{{ active.recovery.revision===active.revision?'恢复草稿':'采用草稿替换编辑区' }}</button>
              </div>
            </div>
          </div>
        </div>
        <details v-if="children.length" ref="childList" class="child-pages">
          <summary>子页面 · {{ children.length }}</summary>
          <div><button v-for="child in children" :key="child.id" @click="openNote(child.id)"><FileText/>{{ child.title }}</button></div>
        </details>
        <footer v-if="active">
          <div class="status">
            <i v-if="active.dirty || active.recovery"></i><Check v-else/>
            {{ active.writing?'正在保存':active.pending?'保存结果待核':active.recovery?'等待核对草稿':active.dirty?(active.draftSaved?'草稿已保留 · 未正式保存':'未保存'):'已保存到本机' }}
          </div>
          <span class="stat">第 {{ line }} 行 / 共 {{ lines }} 行　 ·　修订 {{ active.revision }}</span>
        </footer>
      </div>
    </main>
    <PageDialog ref="pageDialog" :tree="tree" @active="managing=$event" @created="created"/>
    <dialog ref="linkDialog" aria-label="插入页面链接" @close="editor?.view.focus()">
      <div class="card">
        <button class="icon close" aria-label="关闭" @click="linkDialog?.close()"><X/></button>
        <h2>插入页面链接</h2>
        <input autofocus v-model="linkFilter" placeholder="按标题查找页面" aria-label="按标题查找页面"
          @keydown.enter="confirmLink">
        <div class="link-list">
          <button v-for="item in linkTargets" :key="item.id" @click="insertLink(item)">
            <span>{{ tree.path(item.id).map(n=>n.title).join(' / ') }}</span><ChevronRight/>
          </button>
          <p v-if="!linkTargets.length">{{ notes.length===1?'先创建另一篇笔记，再插入链接。':'没有匹配的页面' }}</p>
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
.desktop {
  --ink:#243c3c; --accent:#14675f; --muted:#657774; --pale:#deefeb;
  --sidebar:#f5f8f7; --line:#e2e9e6;
}
.desktop aside { position:static }
.entry { justify-content:flex-start; padding:0 11px; height:39px; gap:11px; flex-shrink:0; margin-bottom:3px }
.entry[aria-pressed=true] { color:var(--accent); background:#dceee8; font-weight:600 }
.desktop :deep(.node.current),.tab.chosen { background:var(--pale); color:var(--accent) }
.desktop :deep(.tree-heading) { margin-top:8px }
.desktop :deep(nav) { flex:0 1 auto; max-height:none; min-height:40px; margin-bottom:10px }
.desktop aside:has(.outline) :deep(nav) { max-height:43vh }
.side-label { margin:6px 0 4px; font-size:12px }
.device { margin:auto 0 12px; justify-content:flex-start; gap:9px; color:var(--muted); font-size:13px; flex:none }
.device span { text-align:left; overflow:hidden; text-overflow:ellipsis; flex:1 }
.device svg,.path svg { flex:none }
.child-pages { flex:none }
.child-pages summary { cursor:pointer; padding:5px 6px }
.path span { padding-right:16px }
.tab { max-width:100% }
.tab [role=tab] { min-width:0 }
.tab.chosen .close-tab:hover { background:#c7e6de }
.card input { width:100%; font:inherit; border:1px solid var(--line); padding:9px; border-radius:7px; outline-color:var(--accent) }
.link-list { margin-top:10px }
.link-list button { text-align:left }
.device svg { width:16px }
.writing { flex:1; min-height:0; display:flex; flex-direction:column }
.actions { margin-left:auto; flex:none }
.crumb span { color:var(--muted) }
.tools { padding:5px 16px; justify-content:safe center; border-bottom:1px solid var(--line); overflow-x:auto }
.tools button { flex:none }
.status { color:var(--accent) }
.toast { z-index:3 }
button.save:not(:disabled):hover,button.primary:hover { background:#0c504a }
</style>
