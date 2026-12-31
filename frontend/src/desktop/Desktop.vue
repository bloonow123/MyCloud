<script setup lang="ts">
import {computed,defineAsyncComponent,nextTick,onMounted,onUnmounted,ref,shallowRef,watch} from 'vue'
import {invoke} from '@tauri-apps/api/core'
import {listen,type UnlistenFn} from '@tauri-apps/api/event'
import {getCurrentWindow} from '@tauri-apps/api/window'
import {ArrowLeft,ArrowUpRight,BookOpen,Check,ChevronDown,ChevronRight,CodeXml,FileText,FolderPlus,GitBranch,HardDrive,
  Info,Link2,PanelLeft,PanelLeftClose,Plus,RefreshCw,Save,Search,Settings,TextSearch,X} from '@lucide/vue'
import type {Mode} from '../editor'
import Knowledge from '../Knowledge.vue'
import {call,child,errorMessage,title,type Library,type Place,type Point,type Operation,type Outcome} from './api'
import {useDocuments,type Tab} from './documents'
import {loadTypography,typographyStyle} from './typography'
import TypographyDialog from './TypographyDialog.vue'
import LibraryPicker from './LibraryPicker.vue'
import FileTree,{type FileAction} from './FileTree.vue'
import SidebarPane from './SidebarPane.vue'
import EditorTools from './EditorTools.vue'
import GitDialog from './GitDialog.vue'
import SearchDialog,{type SearchKind} from './SearchDialog.vue'
import FileDialog from './FileDialog.vue'
import LinksDialog from './LinksDialog.vue'
import Modal from './Modal.vue'

const AboutDialog=defineAsyncComponent(()=>import('./AboutDialog.vue'))
const aboutOpen=ref(false)
const library=shallowRef<Library>()
const points=shallowRef<Point[]>([])
const host=ref<HTMLElement>(),imageInput=ref<HTMLInputElement>()
const picker=ref(true),selecting=ref(false),selectionError=ref('')
const sidebar=ref(true),outlineOpen=ref(true),pointsOpen=ref(true),replacing=ref(false)
const mapOpen=ref(false),mountedMap=ref(false),refreshKey=ref(0)
const tree=ref<InstanceType<typeof FileTree>>()
const settings=ref(loadTypography()),settingsOpen=ref(false)
const style=computed(()=>typographyStyle(settings.value))
const showGit=ref(false)
const links=ref<'backlinks'|'problems'>()
const search=shallowRef<{kind:SearchKind;scope:string;source?:EditSource}>()
const manage=ref<{kind:Exclude<FileAction,'search'>;path:string;suggestion?:string}>()
const previous=ref<string>()
const collect=shallowRef<EditSource>(),pointName=ref(''),pointError=ref('')
const message=ref(''),warning=ref(''),warnings=ref<string[]>([])
const processing=ref(false),refreshing=ref(false)
let timer:number|undefined
function warn(msg:string){
  if(collect.value){pointError.value=msg;return}
  message.value=msg
  clearTimeout(timer)
  timer=window.setTimeout(()=>message.value='',4500)
}
const {tabs,active,dirty,saving,opening,conflict,open,focus,remove,clear,measure,compare,reconcile,save,saveAll,resolveConflict}
  =useDocuments(host,library,settings,warn,()=>find('article'),go,reveal)
const dirtyIds=computed(()=>new Set(dirty.value.map(t=>t.path)))
const currentHeading=computed(()=>active.value?.headings.filter(h=>h.line<=active.value!.line).at(-1)?.line)
const blocked=computed(()=>selecting.value||saving.value||processing.value||opening.value)
const closing=shallowRef<Tab|'exit'|'switch'>()
const modes:{name:string;mode:Mode}[]=[{name:'即时编辑',mode:'live'},{name:'源码',mode:'raw'},{name:'阅读',mode:'read'}]
const targetTabs=computed(()=>{
  const item=closing.value
  return typeof item==='object'?[item]:dirty.value
})
function closeModal(){void nextTick(()=>{if(!mapOpen.value&&!picker.value&& !document.querySelector('dialog[open]'))active.value?.editor.focus()})}

let sync=0
let reschedule:number|undefined
let pendingMedia=false
async function refresh(rescan=false,media=false){
  const old=library.value
  if(!old)return
  if(processing.value&&!rescan){pendingMedia||=media;return}
  const n=++sync
  refreshing.value=true
  try{
    const next=await call<Library>(old.session,'list_library',{rescan})
    if(n!==sync||next.session!==library.value?.session)return
    const different=old.generation!==next.generation
    if(different||rescan)library.value=next
    const snapshot=library.value
    warning.value=''
    if(media||pendingMedia||rescan){refreshKey.value++;pendingMedia=false;media=true}
    if(different||rescan||media)await reconcile(snapshot,media)
    if(next.generation&&n===sync&&(different||rescan||pointsSession!==next.session||pointsGeneration!==next.generation)){
      const data=await call<Point[]>(next.session,'list_points')
      if(n===sync){points.value=data;pointsSession=next.session;pointsGeneration=next.generation}
    }
    if(!next.generation&&n===sync){
      clearTimeout(reschedule)
      reschedule=window.setTimeout(()=>void refresh(),350)
    }
  }catch(e){if(n===sync)warning.value=errorMessage(e)}
  finally{if(n===sync)refreshing.value=false}
}
let pointsSession='',pointsGeneration=-1
async function attach(next:Library){
  sync++
  clearTimeout(reschedule)
  clear()
  mapOpen.value=mountedMap.value=false
  previous.value=undefined
  library.value=next
  points.value=[];sidebar.value=true;picker.value=false;warning.value=''
  await nextTick()
  await refresh()
}
async function choose(name?:string,url?:string){
  if(selecting.value)return
  selecting.value=true
  selectionError.value=''
  try{
    const current=library.value?.session??null
    const chosen=await invoke<Library|null>(url?'clone_repository':'select_library',{current,name:name??null,url})
    if(chosen)await attach(chosen)
  }catch(e){selectionError.value=errorMessage(e)}
  finally{selecting.value=false}
}
function askClose(target:Tab|'switch'|'exit'){
  if(blocked.value)return
  if(typeof target==='object'?!target.dirty:!dirty.value.length){void finish(target);return}
  closing.value=target
}
async function finish(target:Tab|'switch'|'exit'){
  if(target==='exit')await getCurrentWindow().destroy()
  else if(target==='switch'){selectionError.value='';picker.value=true}
  else remove(target)
}
async function confirmClose(write:boolean){
  const target=closing.value
  if(!target)return
  closing.value=undefined
  if(write){
    if(typeof target==='object'){
      if(!await save(target)||target.dirty)return
    }else if(!await saveAll()||dirty.value.length)return
  }
  await finish(target)
}
function showMap(){mapOpen.value=mountedMap.value=true}
function back(){
  if(mapOpen.value){mapOpen.value=false;void focus();return}
  const old=previous.value
  previous.value=undefined
  if(old===':map')showMap()
  else if(old&&tabs.some(t=>t.path===old))void open({path:old})
}
function go(place:Place){
  links.value=search.value=undefined
  if(mapOpen.value)previous.value=':map'
  else if(active.value&&active.value.path!==place.path)previous.value=active.value.path
  mapOpen.value=false
  void nextTick(()=>open(place))
}
function reveal(path:string,folder=true){
  search.value=undefined;mapOpen.value=false;sidebar.value=true
  void nextTick(()=>tree.value?.reveal(path,folder))
}
// A clean tab can reload behind a modal. The same line and column may now
// refer to different text, so pin the document before asking for a target.
function editSource(tab:Tab){
  return {tab,path:tab.path,state:tab.editor.view.state}
}
type EditSource=ReturnType<typeof editSource>
function stillEditing({tab,path,state}:EditSource){
  const current=tab.editor.view.state
  if(active.value===tab&&tab.path===path&&!current.readOnly&&
    current.doc===state.doc&&current.selection.eq(state.selection))return true
  warn('文章或选区已变化，请重新选择原文。')
  return false
}
function find(kind:SearchKind,scope=''){
  if(kind==='article'||kind==='point'){
    if(!active.value||active.value.mode==='read')return
    search.value={kind,scope,source:editSource(active.value)}
  }else search.value={kind,scope}
}
async function insert(path:string,name?:string){
  const source=search.value?.source
  search.value=undefined
  if(!source||!stillEditing(source)){closeModal();return}
  const {tab,path:from,state:before}=source
  try{
    const url=await invoke<string>('link_url',{path:from,target:path,point:name??null})
    if(!stillEditing(source)){closeModal();return}
    const {main}=before.selection
    const label=(before.sliceDoc(main.from,main.to)||name||title(path)).replace(/[[\]\\]/g,'\\$&').replace(/\r?\n/g,' ')
    tab.editor.insertLink('['+label+']('+url+')')
  }catch(e){warn(errorMessage(e))}
}
function askCollect(){
  if(!active.value||active.value.mode==='read')return
  const source=editSource(active.value)
  const {state}=source
  const {from,to}=state.selection.main
  const text=state.sliceDoc(from,Math.min(to,from+60)).split('\n')[0]
  pointName.value=text.replace(/^#+\s+/,'').trim()||title(active.value.path)
  pointError.value='';collect.value=source
}
function collectSelection(){
  const source=collect.value
  if(source&&stillEditing(source)&&source.tab.editor.collect(pointName.value)){
    collect.value=undefined
    closeModal()
  }
}
function pickedImage(){
  const file=imageInput.value?.files?.[0]
  if(file&&active.value)void active.value.editor.insertImage(file)
  if(imageInput.value)imageInput.value.value=''
}
const missingParent=computed(()=>{
  const tab=active.value
  if(tab?.other!=='missing')return
  const dirs=new Set(library.value?.entries.filter(e=>e.dir).map(e=>e.path))
  let dir=''
  for(const name of tab.path.split('/').slice(0,-1)){
    const path=child(dir,name)
    if(!dirs.has(path))return {dir,name,path}
    dir=path
  }
})
function fileAction(kind:FileAction,path='',suggestion?:string){
  if(blocked.value)return
  if(kind==='search')find('full',path)
  else manage.value={kind,path,suggestion}
}
function affectedTabs(path:string){
  return tabs.filter(t=>t.path===path||t.path.startsWith(path+'/'))
}
const moveSaves=computed(()=>{
  const item=manage.value
  if(!item||item.kind!=='move'&&item.kind!=='rename')return []
  return affectedTabs(item.path).filter(t=>t.dirty).map(t=>t.path)
})
async function execute(request:Operation,approvedSaves:readonly string[]=[]){
  const lib=library.value
  if(!lib||blocked.value)throw new Error('有文件操作正在进行，请稍后重试')
  const affected='path' in request?affectedTabs(request.path):[]
  if(request.action==='recycle'&&affected.some(t=>t.dirty))throw new Error('请先保存或关闭即将回收的文章，未保存输入仍在标签中。')
  const destination=request.action==='copy'||request.action==='move'?request.to:request.action==='create'?request.path:''
  if(destination){
    const key=destination.toLowerCase()
    // Creating an empty parent restores access to a missing tab, never its file.
    const emptyFolder=request.action==='create'&&request.dir
    const retained=tabs.some(t=>{
      if(request.action==='move'&&affected.includes(t))return false
      const path=t.path.toLowerCase()
      return path===key||!emptyFolder&&path.startsWith(key+'/')
    })
    if(retained)throw new Error('目标位置已有打开的文章。请先处理该标签中保留的输入。')
  }
  processing.value=true
  try{
    // The backend maintains links in saved files, not in editor buffers.
    if(request.action==='move'){
      for(const tab of affected){
        if(!tab.dirty)continue
        if(!approvedSaves.includes(tab.path)||!await save(tab)){
          throw new Error('「'+tab.path+'」尚未保存，未执行移动或改名。请核对后重试。')
        }
      }
      if(affected.some(t=>t.dirty))throw new Error('保存期间又有输入，未执行移动或改名。请重新确认。')
    }
    const result=await call<Outcome>(lib.session,'organize_files',{request})
    if(request.action==='move'){
      for(const tab of affected)tab.path=request.to+tab.path.slice(request.path.length)
    }else if(request.action==='recycle'){
      for(const tab of affected)remove(tab)
    }
    await refresh(true)
    if(result.warnings.length)warnings.value=result.warnings
    else if(result.updated.length)warn('已维护 '+result.updated.length+' 篇文章中的链接')
    if(request.action==='create'){
      if(request.dir)reveal(request.path)
      else await open({path:request.path})
    }else if(request.action==='copy')await open({path:request.to})
    else if(request.action==='move')reveal(request.to,lib.entries.some(e=>e.path===request.path&&e.dir))
    else if(request.action==='repair'&&!result.updated.length&&!result.warnings.length)warn('没有可确切改写的链接，请核对原文。')
  }catch(e){
    await refresh(true)
    throw e
  }finally{processing.value=false}
}
// WebView reload bypasses onCloseRequested, including while a dialog is open.
// Capture before CodeMirror can also treat Ctrl+Shift+F as Ctrl+F.
function captureKeys(e:KeyboardEvent){
  const mod=e.ctrlKey||e.metaKey
  const key=e.key.toLowerCase()
  if(key==='f5'||(mod&&!e.altKey&&(key==='r'||e.code==='KeyR'))){
    e.preventDefault()
    e.stopPropagation()
    if(mod||e.altKey||e.shiftKey||e.isComposing||e.repeat)return
    if(!picker.value&&!blocked.value&&!refreshing.value&&!document.querySelector('dialog[open]'))void refresh(true)
    return
  }
  if(!mod||e.isComposing||e.defaultPrevented||picker.value||document.querySelector('dialog[open]'))return
  if(key==='p'||key==='f'&&e.shiftKey){
    e.preventDefault()
    e.stopPropagation()
    find(key==='p'?'quick':'full')
  }
}
function keys(e:KeyboardEvent){
  if(e.key==='Escape')dismiss()
  if(e.isComposing||e.defaultPrevented||picker.value||document.querySelector('dialog[open]'))return
  if(e.altKey&&e.key==='ArrowLeft'){e.preventDefault();back();return}
  if(!e.ctrlKey&&!e.metaKey)return
  const k=e.key.toLowerCase()
  if(mapOpen.value||!['s','/','w','n','tab','k','f',','].includes(k))return
  e.preventDefault()
  if(k==='n')fileAction('file')
  if(k===',')settingsOpen.value=true
  const tab=active.value
  if(!tab)return
  if(k==='s')void save(tab)
  else if(k==='/')tab.editor.setMode(tab.mode==='raw'?'live':'raw')
  else if(k==='w')askClose(tab)
  else if(k==='tab'){
    const i=(tabs.indexOf(tab)+(e.shiftKey?-1:1)+tabs.length)%tabs.length
    void focus(tabs[i])
  }
  else if(k==='f')tab.editor.run('find')
  else if(k==='k'&&tab.mode!=='read')find(e.altKey?'point':'article')
}
const unsub:UnlistenFn[]=[]
onMounted(async()=>{
  window.addEventListener('keydown',captureKeys,true)
  window.addEventListener('keydown',keys)
  try{
    unsub.push(await listen<{session:string;error?:string;media:boolean}>('library-changed',e=>{
      if(e.payload.session!==library.value?.session)return
      if(e.payload.error)warning.value=e.payload.error
      else void refresh(false,e.payload.media)
    }))
    unsub.push(await getCurrentWindow().onCloseRequested(e=>{
      if(document.querySelector('dialog[open]')||blocked.value){e.preventDefault();return}
      if(dirty.value.length){e.preventDefault();askClose('exit')}
    }))
    const current=await invoke<Library|null>('current_library')
    if(current&&!library.value)await attach(current)
  }catch(e){selectionError.value=errorMessage(e)}
})
onUnmounted(()=>{
  window.removeEventListener('keydown',captureKeys,true)
  window.removeEventListener('keydown',keys)
  for(const off of unsub)off()
  clearTimeout(timer);clearTimeout(reschedule);clear()
})
watch(()=>active.value?.mode,()=>{replacing.value=false})

const comparison=computed(()=>{
  const c=conflict.value
  if(!c?.disk)return []
  const a=c.disk.text,b=c.local
  let left=0,right=0
  const size=Math.min(a.length,b.length)
  while(left<size&&a[left]===b[left])left++
  while(left+right<size&&a[a.length-1-right]===b[b.length-1-right])right++
  return [a,b].map(s=>({before:(left>240?'…':'')+s.slice(Math.max(0,left-240),left),
    highlight:s.slice(left,s.length-right),after:s.slice(s.length-right,s.length-right+240)+(right>240?'…':'')}))
})
const menu=ref<{left:number;top:number}>()
function selectionMenu(e:MouseEvent){
  if(active.value?.selected&&active.value.mode!=='read'){
    e.preventDefault()
    menu.value={left:Math.min(e.clientX,innerWidth-185),top:Math.min(e.clientY,innerHeight-128)}
  }
}
function dismiss(){menu.value=undefined}
function scrollTabs(event:WheelEvent){
  const el=event.currentTarget as HTMLElement
  if(el.scrollWidth>el.clientWidth&&event.deltaY){event.preventDefault();el.scrollLeft+=event.deltaY}
}
onMounted(()=>window.addEventListener('mousedown',dismiss))
onUnmounted(()=>window.removeEventListener('mousedown',dismiss))
</script>
<template>
  <div class="workspace desktop" :class="{configuring:settingsOpen}">
    <LibraryPicker v-if="picker" :current="library?.name" :busy="selecting" :error="selectionError"
      @choose="choose" @about="aboutOpen=true" @clear="selectionError=''" @back="picker=false;closeModal()"/>
    <Knowledge v-if="library&&mountedMap" v-show="mapOpen&&!picker" :key="library.session" :visible="mapOpen&&!picker"
      :library="library" :points="points" :refresh-key="refreshKey" @back="back" @open="go"
      @search="find($event?'full':'quick')" @warn="warn"/>
    <SidebarPane v-if="library" v-show="!picker&&!mapOpen&&sidebar&&!settingsOpen">
      <div class="brand">
        <button class="about" title="关于 MyCloud" aria-label="关于 MyCloud" @click="aboutOpen=true">
          <img src="./cloud.svg" alt="">MyCloud<Info/>
        </button>
        <button class="icon" title="收起侧栏" aria-label="收起侧栏" @click="sidebar=false"><PanelLeftClose/></button>
      </div>
      <div class="lookup">
        <button class="entry quick" title="快速打开 (Ctrl+P)" @click="find('quick')"><Search/>快速打开<kbd>Ctrl P</kbd></button>
        <button class="icon" title="全文搜索 (Ctrl+Shift+F)" aria-label="全文搜索" @click="find('full')"><TextSearch/></button>
      </div>
      <button class="entry islands" @click="showMap">知识云图<ArrowUpRight/></button>
      <FileTree ref="tree" :key="library.session" :session="library.session" :entries="library.entries" :active="active?.path" :name="library.name"
        :dirty="dirtyIds" @open="previous=undefined;open({path:$event})" @action="fileAction"/>
      <template v-if="active?.headings.length">
        <button class="outline-toggle" :aria-expanded="outlineOpen" @click="outlineOpen=!outlineOpen">
          <ChevronDown v-if="outlineOpen"/><ChevronRight v-else/>本篇大纲
        </button>
        <div v-show="outlineOpen" class="outline">
          <button v-for="h in active.headings" :key="h.line" :style="{paddingLeft:(h.level*11)+'px'}"
            :class="{here:h.line===currentHeading}" :title="h.text" @click="active?.editor.jump(h.line)">{{h.text}}</button>
        </div>
      </template>
      <template v-if="active?.points.length">
        <button class="outline-toggle" :aria-expanded="pointsOpen" @click="pointsOpen=!pointsOpen">
          <ChevronDown v-if="pointsOpen"/><ChevronRight v-else/>本篇知识点
        </button>
        <div v-show="pointsOpen" class="outline page-points">
          <button v-for="p in active.points" :key="p.line" :class="{here:p.line<=active.line&&active.line<=p.endLine}"
            :title="p.name" @click="active?.editor.jump(p.line)">
            <i :style="{backgroundColor:'hsl('+p.hue+' 54% 46%)'}"></i><span>{{p.name}}</span><small>{{p.line}}–{{p.endLine}}</small>
          </button>
        </div>
      </template>
      <div class="mountains"></div>
      <div class="shelf">
        <button title="检查已保存的链接与标记" @click="links='problems'"><Link2/>检查链接</button>
        <button class="entry settings" title="排版设置 (Ctrl+,)" @click="settingsOpen=true"><Settings/>排版设置</button>
      </div>
      <button class="device" @click="showGit=true"><GitBranch/><span>Git 版本管理</span></button>
      <button class="device" :title="library.name" :disabled="blocked" @click="askClose('switch')"><HardDrive/><span>{{library.name}}</span>切换知识库</button>
    </SidebarPane>
    <main v-show="!picker&&!mapOpen">
      <header>
        <button v-if="!sidebar" class="icon" aria-label="展开侧栏" @click="sidebar=true"><PanelLeft/></button>
        <button v-if="previous" class="back" title="返回 (Alt+←)" @click="back"><ArrowLeft/>{{previous===':map'?'返回云图':'返回'}}</button>
        <div class="tabs" role="tablist" aria-label="已打开的文章" @wheel="scrollTabs">
          <div v-for="t in tabs" :key="t.path" class="tab" :class="{chosen:active===t}">
            <button role="tab" :aria-selected="active===t" :title="t.path" @click="open({path:t.path})">
              <i v-if="t.dirty" title="未保存"></i><FileText v-else/>
              <span>{{title(t.path)}}</span><b v-if="t.other||t.error" title="需要核对">!</b>
            </button>
            <button class="close-tab" :aria-label="'关闭：'+t.path" :disabled="blocked" @click="askClose(t)"><X/></button>
          </div>
        </div>
        <button class="icon new-page" title="新建文章 (Ctrl+N)" aria-label="新建根目录文章" @click="fileAction('file')"><Plus/></button>
        <div class="actions" v-if="active">
          <div class="modes">
            <button v-for="m in modes" :key="m.mode" :aria-pressed="active.mode===m.mode" @click="active.editor.setMode(m.mode)">
              <CodeXml v-if="m.mode==='raw'"/><BookOpen v-if="m.mode==='read'"/>{{m.name}}
            </button>
          </div>
          <button class="save" title="保存到本机 (Ctrl+S)" :disabled="active.writing||!active.dirty&&active.other!=='missing'" @click="save(active)">
            <Save/>{{active.writing?'保存中':'保存'}}
          </button>
        </div>
      </header>
      <div v-if="warning||library?.errors.length" role="alert" class="notice">
        <span>{{warning||library?.errors[0]}}</span>
        <button @click="links='problems'">查看</button>
      </div>
      <div v-if="active?.other" role="alert" class="notice">
        <span v-if="missingParent">原目录「{{missingParent.path}}」不在目录树中。输入仍保留，可先新建目录再恢复文章。</span>
        <span v-else>{{active.other==='changed'?'磁盘文件已被修改，保留了当前输入。':active.other==='missing'?'文章已移走或删除，编辑内容仍保留。':'无法读取最新文件，保留了编辑内容。'}}</span>
        <button v-if="missingParent" :disabled="blocked" @click="fileAction('folder',missingParent.dir,missingParent.name)">新建父目录…</button>
        <button v-else-if="active.other==='changed'" @click="compare(active)">查看差异</button>
        <button v-else-if="active.other==='missing'" @click="save(active)">重新创建…</button>
        <button v-else-if="active.other==='unreadable'" @click="refresh(true)">重试</button>
      </div>
      <div class="writing">
        <EditorTools v-if="active" :readonly="active.mode==='read'" :has-selection="active.selected" @run="active?.editor.run($event)"
          @image="imageInput?.click()" @reference="find('article')" @cite="find('point')" @collect="askCollect" @backlinks="links='backlinks'"/>
        <input ref="imageInput" type="file" hidden accept="image/png,image/jpeg,image/webp,image/gif,image/bmp" @change="pickedImage">
        <div v-if="active?.error" role="alert" class="notice"><span>{{active.error}}</span><button @click="active.error=''">关闭</button></div>
        <div class="paper">
          <div ref="host" class="editors" :style="style" :class="{replacing}" @contextmenu="selectionMenu"></div>
          <button v-if="active?.mode!=='read'" class="replace-toggle" :aria-expanded="replacing" :aria-label="replacing?'收起替换':'展开替换'" @click="replacing=!replacing;measure()">
            <ChevronDown v-if="replacing"/><ChevronRight v-else/>
          </button>
          <div v-if="!active" class="empty">
            <span v-if="opening">正在打开文章…</span>
            <template v-else>
              <img src="./cloud.svg" alt="">
              <h2>{{library?.name}}</h2>
              <p>{{library?.entries.length?'在左侧打开文章，或按 Ctrl+P 快速查找。':'在这个目录里写下第一篇 Markdown 文章。'}}</p>
              <div class="row">
                <button class="primary" @click="fileAction('file')"><Plus/>新建文章</button>
                <button @click="fileAction('folder')"><FolderPlus/>新建目录</button>
              </div>
            </template>
          </div>
        </div>
      </div>
      <footer v-if="library">
        <button class="sync" title="重新扫描磁盘文件" aria-label="刷新知识库" :disabled="refreshing" @click="refresh(true)">
          <RefreshCw/>{{refreshing||!library.generation?'索引中…':library.watching?'刷新':'定期扫描'}}
        </button>
        <div class="status" v-if="active">
          <Check v-if="!active.dirty&&!active.other"/>
          {{active.writing?'正在保存…':active.other?'磁盘有变化':active.dirty?'未保存':'已保存到本机'}}
        </div>
        <span v-if="active" class="stat" :title="active.path">第 {{active.line}} 行，第 {{active.column}} 列</span>
      </footer>
    </main>
    <div v-if="menu" class="selection-menu" :style="{top:menu.top+'px',left:menu.left+'px'}" @mousedown.stop.prevent>
      <button @click="menu=undefined;askCollect()">收为知识点</button>
      <button @click="menu=undefined;find('article')">插入文章链接</button>
      <button @click="menu=undefined;find('point')">引用知识点</button>
    </div>
    <SearchDialog v-if="search&&library" :library="library" :points="points" :kind="search.kind" :scope="search.scope"
      @close="search=undefined;closeModal()" @open="go" @insert="insert" @folder="reveal"/>
    <FileDialog v-if="manage&&library" :library="library" :kind="manage.kind" :path="manage.path" :suggestion="manage.suggestion"
      :move-saves="moveSaves" :execute="execute" @close="manage=undefined;closeModal()"/>
    <LinksDialog v-if="links&&library" :library="library" :points="points" :path="links==='backlinks'?active?.path:undefined" :execute="execute"
      @close="links=undefined;closeModal()" @open="go"/>
    <GitDialog v-if="showGit&&library" :session="library.session" :dirty-count="dirty.length" :save-all="saveAll"
      @changed="refresh(true)" @close="showGit=false;tree?.refreshGit();closeModal()"/>
    <AboutDialog v-if="aboutOpen" @close="aboutOpen=false;closeModal()"/>
    <TypographyDialog v-if="settingsOpen" v-model="settings" :source="active?.mode==='raw'" :paper="active?.editor.view.contentDOM"
      @close="settingsOpen=false;closeModal()"/>
    <Modal v-if="collect" title="收为知识点" @close="collect=undefined;closeModal()">
      <form @submit.prevent="collectSelection">
        <p>{{!collect.state.selection.main.empty?'将选中的连续源码行标为知识点。':'未选中文字，将标记整篇文章。'}}保存正文后，全库视图随之更新。</p>
        <label for="point-name">知识点名称</label>
        <input id="point-name" v-model="pointName" autofocus @focus="($event.target as HTMLInputElement).select()">
        <div v-if="pointError" role="alert">{{pointError}}</div>
        <div class="row"><button type="button" @click="collect=undefined;closeModal()">取消</button><button class="primary">插入标记</button></div>
      </form>
    </Modal>
    <Modal v-if="conflict" :title="conflict.disk?'文件已经变化':'原文件已不存在'" wide @close="resolveConflict('cancel')">
      <p>{{conflict.tab.path}} · {{conflict.disk?'采用磁盘版本会放弃当前输入；覆盖保存会替换左侧内容。':'仅在原路径仍为空时重新创建。'}}</p>
      <div v-if="conflict.tab.error" role="alert">{{conflict.tab.error}}</div>
      <div v-if="conflict.disk" class="compare">
        <section v-for="(part,i) in comparison" :key="i">
          <strong>{{i?'当前编辑内容':'磁盘最新版本'}}</strong>
          <pre><span>{{part.before}}</span><mark>{{part.highlight}}</mark>{{part.after}}</pre>
        </section>
      </div>
      <div class="row">
        <button autofocus @click="resolveConflict('cancel')">取消</button>
        <button v-if="conflict.disk" @click="resolveConflict('disk')">采用磁盘版本</button>
        <button class="danger" @click="resolveConflict('overwrite')">{{conflict.disk?'覆盖保存':'重新创建'}}</button>
      </div>
    </Modal>
    <Modal v-if="closing" :title="closing==='exit'?'退出 MyCloud？':closing==='switch'?'切换知识库？':'关闭文章？'" @close="closing=undefined;closeModal()">
      <p>以下文章有未保存的修改。放弃后不会保留本机草稿。</p>
      <div v-for="tab in targetTabs" :key="tab.path" class="closing-item">{{tab.path}}</div>
      <div class="row">
        <button @click="closing=undefined;closeModal()">取消</button>
        <button class="danger" @click="confirmClose(false)">放弃修改</button>
        <button class="primary" @click="confirmClose(true)">{{closing==='exit'?'保存并退出':closing==='switch'?'保存并切换':'保存并关闭'}}</button>
      </div>
    </Modal>
    <Modal v-if="warnings.length" title="请核对未能处理的文件" @close="warnings=[]">
      <p v-for="(item,i) in warnings" :key="i">{{item}}</p>
      <div class="row"><button @click="warnings=[]">知道了</button></div>
    </Modal>
    <div class="toast" v-if="message" role="status">{{message}}</div>
  </div>
</template>

<style scoped>
.desktop { background:var(--mc-paper); color:var(--ink); --settings-width:clamp(300px,26vw,348px) }
.desktop.configuring { padding-left:var(--settings-width) }
.brand { height:64px; padding:0 3px; margin:0; gap:8px }
.brand img { width:33px; height:33px }
.brand .icon { margin-left:auto }
.brand .about { height:38px; padding:0; letter-spacing:inherit }
.brand .about svg { width:15px; color:var(--muted) }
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
.side-pane :deep(.tree-heading),.outline-toggle {
  font-size:12px; font-weight:600; height:27px; padding-left:4px; margin:2px 0; flex:none;
}
.side-pane :deep(nav) { flex:0 1 auto; min-height:54px; max-height:none; margin:0 }
.side-pane:has(.outline-toggle[aria-expanded=true]) :deep(nav) { max-height:40vh }
.side-pane :deep(.node) { height:27px; color:var(--ink) }
.side-pane :deep(.node.current),.tab.chosen {
  background:var(--pale); color:var(--accent); font-weight:600;
}
.side-pane :deep(.node:not(.current):hover) { background:#e3ede7 }
.side-pane :deep(.page-link svg) { width:15px; color:var(--muted) }
.outline-toggle { justify-content:flex-start; gap:5px; margin-top:5px }
.outline-toggle svg { width:15px }
.outline { flex:0 1 auto; min-height:25px; max-height:22vh; margin:0 2px 0 10px }
.outline button { color:var(--muted); border-color:var(--line); height:23px; font-size:12px }
.outline button.here { color:var(--accent); border-color:var(--accent) }
.page-points button { display:flex; align-items:center; gap:7px; padding:0 7px 0 10px }
.page-points button i { flex:none; width:8px; height:8px; border-radius:50%; opacity:.8 }
.page-points button span { color:inherit; white-space:nowrap; overflow:hidden; text-overflow:ellipsis }
.page-points small { margin-left:auto; font-size:11px; font-variant-numeric:tabular-nums }
.mountains {
  flex:1 3 114px; min-height:62px; max-height:155px;
  margin:auto -14px 0; pointer-events:none;
  background:url('./mountains.svg') center 25% / cover no-repeat;
  mask-image:linear-gradient(transparent,#000 11%,#000 75%,transparent);
}
.shelf { display:flex; flex:none }
.shelf button { padding:0 8px; gap:5px; font-size:13px }
.shelf .settings { margin-left:auto }
@container (max-width:214px) {
  .shelf button { padding-inline:4px }
  .entry kbd { display:none }
  .brand { gap:4px }
}
.device { justify-content:flex-start; gap:8px; color:var(--muted); flex:none; padding-inline:8px; height:32px }
.device span { text-align:left; overflow:hidden; text-overflow:ellipsis; flex:1 }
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
footer { height:33px; color:var(--muted); padding:0 16px; gap:14px; white-space:nowrap }
.status { color:var(--accent) }
.stat { min-width:0; overflow:hidden; text-overflow:ellipsis }
.sync { height:28px; padding-inline:5px; flex:none }
.sync svg { width:15px }
.selection-menu {
  position:fixed; z-index:40; display:grid; min-width:164px; padding:5px;
  background:var(--mc-paper,white); border:1px solid var(--line); border-radius:9px;
  box-shadow:0 8px 24px rgba(24,52,46,0.16);
}
.selection-menu button { justify-content:flex-start; gap:8px; height:32px; font-size:13px; color:var(--ink) }
.selection-menu button:first-child { color:var(--accent); font-weight:600 }
.selection-menu button svg { width:15px; height:15px }

.lookup {display:flex;gap:4px;flex:none}
.lookup .quick {flex:1}
.lookup .icon {height:34px}
button.entry.quick {font-size:13px}
.desktop .empty {background:var(--mc-paper);text-align:center;justify-items:center;color:var(--muted);gap:10px}
.empty img {width:54px;opacity:.86}
.empty h2 {font-size:22px;color:var(--ink);font-weight:600;max-width:420px;overflow-wrap:anywhere}
.empty p {font-size:14px}
.empty .row {margin-top:12px}
.compare {display:flex;gap:12px}
.compare section {min-width:0;flex:1}
.compare pre {max-height:43vh;white-space:pre-wrap;overflow-wrap:anywhere;word-break:break-word;tab-size:4}
.compare mark {background:#fde4b7}
.compare section+section mark {background:#c4f1dc}
.tab b {color:#ad4927}
.closing-item {padding:4px 0;overflow-wrap:anywhere}
.toast {z-index:32;max-width:min(750px,90vw);overflow-wrap:anywhere}
</style>
